//! The drawn world's rebase at a zone seam (spec 4.7.5 E3 part 2; 11.4).

use std::sync::Arc;

use bevy::camera::visibility::RenderLayers;
use ocw_core::RiderId;
use ocw_sim::RiderState;
use ocw_world::Route;
use ocw_world::ride_frame::made_up::{HALF_M, LAT, lon_at, seam_world, west_proj};
use ocw_world::world_set::Frame;

use super::*;
use crate::package::{PackageWorld, frame_transform};
use crate::{FlightView, RiderView};

/// A rebase-like frame: 4.4° and a long shift (as 32N → 33N at 47.5 N).
fn frame() -> Frame {
    Frame {
        scale_x: 1.0,
        rotation: 4.4_f64.to_radians(),
        offset: [-152_000.0, 11_500.0],
    }
}

fn close(a: [f64; 3], b: [f64; 3], tol: f64) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() < tol)
}

#[test]
fn a_root_transform_moves_like_the_frame() {
    let f = frame();
    let t = Transform::from_xyz(120.0, 7.0, -40.0)
        .with_rotation(Quat::from_rotation_y(0.3))
        .with_scale(Vec3::new(1.0, 2.0, 1.0));
    let r = rebased_transform(&f, &t);
    for p in [
        Vec3::ZERO,
        Vec3::new(10.0, 1.0, -3.0),
        Vec3::new(-50.0, 0.0, 80.0),
    ] {
        let before = t.transform_point(p);
        let want = f.apply3([before.x.into(), before.y.into(), before.z.into()]);
        let got = r.transform_point(p);
        assert!(
            close([got.x.into(), got.y.into(), got.z.into()], want, 0.05),
            "{got} {want:?}"
        );
    }
    // A tile placed by a member's frame: moved, it is placed by the
    // member's frame after the rebase (`Frame::then`).
    let member = Frame {
        scale_x: 1.0,
        rotation: -0.07,
        offset: [3000.0, -200.0],
    };
    let a = rebased_transform(&f, &frame_transform(&member));
    let b = frame_transform(&member.then(&f));
    assert!(a.translation.distance(b.translation) < 0.05);
    assert!(a.rotation.angle_between(b.rotation) < 1e-5);
}

#[test]
fn views_move_points_and_turn_directions_and_yaws() {
    let f = frame();
    // A unicorn's yaw (counter-clockwise, `Quat::from_rotation_y`): its
    // heading turns with the frame.
    let mut u = FlightView {
        pos: [10.0, 500.0, 20.0],
        yaw: 0.8,
        velocity: [3.0, -4.0],
        landing: Some([1.0, 2.0, 3.0]),
        ..Default::default()
    };
    let before = crate::camera::view_direction(u.yaw, 0.0);
    u.drawn(&f);
    let turned = f.turn([f64::from(before.x), f64::from(before.z)]);
    let after = crate::camera::view_direction(u.yaw, 0.0);
    assert!((f64::from(after.x) - turned[0]).abs() < 1e-5);
    assert!((f64::from(after.z) - turned[1]).abs() < 1e-5);
    assert!(close(u.pos, f.apply3([10.0, 500.0, 20.0]), 1e-6));
    assert_eq!(u.landing, Some(f.apply3([1.0, 2.0, 3.0])));
    // Velocities keep their length.
    assert!((u.velocity[0].hypot(u.velocity[1]) - 5.0).abs() < 1e-9);
    // A photographer's yaw is clockwise (`photographer::facing`).
    let person = crate::photographer::PersonFigure {
        feet: [0.0, 0.0, 0.0],
        lens: [0.0, 1.6, 0.0],
        yaw: 1.1,
        pitch: 0.0,
        crouch: false,
        remote: false,
        seed: 1,
    };
    let mut ph = crate::photographer::PhotographerView {
        person: Some(person),
        ..Default::default()
    };
    let look = crate::photographer::facing(1.1) * Vec3::NEG_Z;
    ph.drawn(&f);
    let p = ph.person.unwrap();
    let look2 = crate::photographer::facing(p.yaw) * Vec3::NEG_Z;
    let t = f.turn([f64::from(look.x), f64::from(look.z)]);
    assert!((f64::from(look2.x) - t[0]).abs() < 1e-5 && (f64::from(look2.z) - t[1]).abs() < 1e-5);
    let mut here = Some(crate::here::HereView {
        at: [10.0, 20.0],
        accuracy_m: 7.0,
    });
    here.drawn(&f);
    let here = here.unwrap();
    assert_eq!((here.at, here.accuracy_m), (f.apply([10.0, 20.0]), 7.0));
    // Nothing moves while the drawn metres are the session's.
    let d = DrawnFrame::default();
    let mut v = vec![crate::PinView {
        number: 1,
        pos: [5.0, 6.0, 7.0],
    }];
    d.map(&mut v);
    assert_eq!(v[0].pos, [5.0, 6.0, 7.0]);
}

#[test]
fn the_obstacles_answer_in_the_new_metres() {
    let f = frame();
    let mut o = crate::camera::CameraObstacles::default();
    o.insert(
        crate::camera::ObstacleLayer {
            kind: "buildings",
            package: 0,
            tile: (0, 0),
        },
        |x, z| ((x - 100.0).abs() < 5.0 && (z + 50.0).abs() < 5.0).then_some(512.0),
    );
    assert_eq!(o.top_at(100.0, -50.0), Some(512.0));
    o.rebased(&f);
    let q = f.apply([100.0, -50.0]);
    assert_eq!(o.top_at(q[0], q[1]), Some(512.0));
    assert_eq!(o.top_at(100.0, -50.0), None);
}

#[test]
fn the_shaders_frames_apply_like_the_frame() {
    let f = frame();
    let v = crate::terrain_shadow::frame_vec4(&f);
    // `terrain_shadow.wesl`'s `frame_xz`.
    let p = [1234.5_f64, -678.0];
    let s = [
        f64::from(v.x) * p[0] + f64::from(v.y) * p[1] + f64::from(v.z),
        -f64::from(v.y) * p[0] + f64::from(v.x) * p[1] + f64::from(v.w),
    ];
    let want = f.apply(p);
    assert!((s[0] - want[0]).abs() < 0.05 && (s[1] - want[1]).abs() < 0.05);
    assert_eq!(
        crate::terrain_shadow::frame_vec4(&Frame::IDENTITY),
        crate::terrain_shadow::IDENTITY_FRAME
    );
    // A new material's uniform: the patterns in place (not all zero).
    let u = crate::terrain_shadow::TerrainShadowUniform::default();
    assert_eq!(u.pattern, crate::terrain_shadow::IDENTITY_FRAME);
    assert_eq!(u.grid, crate::terrain_shadow::IDENTITY_FRAME);
}

#[test]
fn the_tunnel_cut_moves_with_the_world() {
    let f = frame();
    let cut = crate::tunnel_cut::TunnelCut::new(&[crate::tunnel_cut::CutPiece {
        centre: Vec3::new(300.0, 410.0, -20.0),
        direction: Vec2::new(0.6, 0.8),
        half_length: 40.0,
        half_width: 5.0,
        grade: 0.03,
        corners: crate::tunnel_cut::CutPiece::square(40.0, 5.0),
        roof: Default::default(),
    }]);
    let m = cut.moved(&f);
    let c = m.pieces[0];
    let want = f.apply([300.0, -20.0]);
    assert!((f64::from(c.x) - want[0]).abs() < 0.05 && (f64::from(c.z) - want[1]).abs() < 0.05);
    assert_eq!((c.y, c.w), (410.0, 40.0));
    let d = m.pieces[1];
    let t = f.turn([0.6, 0.8]);
    assert!((f64::from(d.x) - t[0]).abs() < 1e-5 && (f64::from(d.y) - t[1]).abs() < 1e-5);
    assert_eq!((d.z, d.w), (5.0, 0.03));
}

/// The made-up road along 47.5 N as a route in the session's metres
/// (32N), 8 km west of 12 E to 8 km east of it.
fn seam_route() -> Route {
    let proj = west_proj();
    let points = (0..=160)
        .map(|i| {
            let east = -HALF_M + 100.0 * f64::from(i);
            let p = proj.project(LAT, lon_at(east));
            [p[0], 500.0, p[1]]
        })
        .collect();
    Route::from_points("seam", "Ada-Landstrasse", points, false, 6.0).unwrap()
}

fn rider(distance: f64) -> RiderView {
    RiderView {
        id: RiderId(1),
        name: "Ada Rider".into(),
        state: RiderState {
            distance,
            ..Default::default()
        },
        power_w: 200.0,
        cadence_rpm: None,
        heart_rate_bpm: None,
        is_local: true,
        bike: ocw_core::ProfileId::Road,
        look: None,
        parts: Vec::new(),
        crash: None,
        wobble: 0.0,
        damage: None,
        cue: Default::default(),
        signs: Default::default(),
    }
}

/// A made-up car in the session's metres, written each frame by an app's
/// view writer (as `view::fill` does) through the drawn frame.
#[derive(Resource)]
struct SessionCar([f64; 3]);

fn write_car(car: Res<SessionCar>, drawn: Res<DrawnFrame>, mut view: ResMut<RideView>) {
    let mut v = vec![crate::traffic::VehicleView {
        id: 7,
        class: ocw_sim::traffic::VehicleClass::Car,
        look: 0,
        pos: car.0,
        heading: [1.0, 0.0],
        lateral: 0.0,
        lane: 0,
        speed: 10.0,
        braking: false,
        indicator: Default::default(),
        line: 0,
        doors: false,
        parked: false,
        stand: None,
        road: None,
    }];
    drawn.map(&mut v);
    view.vehicles = v;
}

#[derive(Resource, Default)]
struct Seen(Vec<Frame>);

fn see(mut r: MessageReader<Rebased>, mut seen: ResMut<Seen>) {
    seen.0.extend(r.read().map(|m| m.frame));
}

/// The rider crosses 12 E (32N → 33N) at the app layer: the drawn world
/// rebases once, 2 km past the seam; the camera, a tile, the route, the
/// car a writer puts into the view and the ground all move together (the
/// camera sees the same picture), a scene on its own layer and the UI
/// stay; true north turns with the frame (the sun stays on the ground).
#[test]
fn a_ride_across_the_seam_rebases_the_drawn_world_once() {
    let set = seam_world();
    let route = seam_route();
    let seam_d = HALF_M;
    let mut view = RideView::new(route.clone());
    view.riders.push(rider(0.0));
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(view)
        .insert_resource(PackageWorld {
            set: Arc::new(set),
            loader: None,
        })
        .init_resource::<crate::camera::CameraObstacles>()
        .init_resource::<Seen>()
        .add_plugins(DrawnFramePlugin)
        .add_systems(Update, write_car)
        .add_systems(PostUpdate, see);
    let ground = app.world().resource::<PackageWorld>().ground();
    app.insert_resource(ground);
    // The east member's tile, the camera 6 m behind and 2 m above the
    // rider, a portrait scene on its own layer and a UI node.
    let east_frame = app.world().resource::<PackageWorld>().set.members()[1].frame;
    let tile = app.world_mut().spawn(frame_transform(&east_frame)).id();
    let at = |d: f64| route.sample(d).position;
    let p0 = at(seam_d + 1500.0);
    let cam = app
        .world_mut()
        .spawn((
            Camera::default(),
            crate::camera::FollowCamera,
            Transform::from_xyz(p0[0] as f32 - 6.0, p0[1] as f32 + 2.0, p0[2] as f32)
                .looking_at(Vec3::new(p0[0] as f32, p0[1] as f32, p0[2] as f32), Vec3::Y),
        ))
        .id();
    let portrait = app
        .world_mut()
        .spawn((Transform::from_xyz(1.0, 2.0, 3.0), RenderLayers::layer(7)))
        .id();
    let ui = app
        .world_mut()
        .spawn((Node::default(), Transform::from_xyz(4.0, 5.0, 6.0)))
        .id();
    app.insert_resource(SessionCar(at(seam_d + 1600.0)));
    let set_rider = |app: &mut App, d: f64| {
        app.world_mut().resource_mut::<RideView>().riders[0]
            .state
            .distance = d;
    };
    // 1.5 and 1.9 km past the seam: no rebase (the band).
    for d in [seam_d - 3000.0, seam_d + 1500.0, seam_d + 1900.0] {
        set_rider(&mut app, d);
        app.update();
        assert!(app.world().resource::<DrawnFrame>().is_session(), "{d}");
    }
    let before = |app: &App| {
        let w = app.world();
        let cam_t = *w.get::<Transform>(cam).unwrap();
        let tile_t = *w.get::<Transform>(tile).unwrap();
        let v = w.resource::<RideView>();
        (cam_t, tile_t, v.vehicles[0].pos, v.grid_north_deg)
    };
    let (cam0, tile0, car0, north0) = before(&app);
    let rider_drawn0 = {
        let v = app.world().resource::<RideView>();
        let l = v.local().unwrap();
        v.track(l.id).sample(l.state.distance).position
    };
    let ground0 = (app.world().resource::<crate::Ground>().0)(rider_drawn0[0], rider_drawn0[2]);
    // 2.1 km past: the rebase.
    set_rider(&mut app, seam_d + 2100.0);
    app.update();
    let d = app.world().resource::<DrawnFrame>();
    assert_eq!(d.ride().rebases, 1);
    assert_eq!(d.ride().member, 1);
    let f = d.last.unwrap();
    // 32N → 33N at 47.5 N: the two grids' convergences, about 4.4°.
    assert!(
        (f.rotation.to_degrees().abs() - 4.4).abs() < 0.3,
        "{}",
        f.rotation.to_degrees()
    );
    assert_eq!(app.world().resource::<PackageWorld>().set.frame_member(), 1);
    let (cam1, tile1, car1, north1) = before(&app);
    // The east tile is in its own metres now.
    assert!(tile1.translation.length() < 0.05, "{}", tile1.translation);
    assert!(tile1.rotation.angle_between(Quat::IDENTITY) < 1e-5);
    // The camera sees the tile as before (the picture is the same).
    let rel0 = cam0.compute_affine().inverse() * tile0.compute_affine();
    let rel1 = cam1.compute_affine().inverse() * tile1.compute_affine();
    for p in [
        Vec3::ZERO,
        Vec3::new(500.0, 0.0, 500.0),
        Vec3::new(-900.0, 3.0, 200.0),
    ] {
        let a = rel0.transform_point3(p);
        let b = rel1.transform_point3(p);
        assert!(a.distance(b) < 0.1, "{a} {b}");
    }
    // The rider is drawn where the moved route puts it: the same place.
    let rider_drawn1 = {
        let v = app.world().resource::<RideView>();
        let l = v.local().unwrap();
        v.track(l.id).sample(seam_d + 2100.0).position
    };
    let moved = f.apply3(route.sample(seam_d + 2100.0).position);
    assert!(
        close(rider_drawn1, moved, 0.01),
        "{rider_drawn1:?} {moved:?}"
    );
    // The ground under the rider answers in the new metres.
    let ground1 = (app.world().resource::<crate::Ground>().0)(rider_drawn1[0], rider_drawn1[2]);
    assert_eq!(ground0.map(|g| g.round()), ground1.map(|g| g.round()));
    // The car the writer puts in (session metres): where the world moved it.
    let want = f.apply3(app.world().resource::<SessionCar>().0);
    assert!(close(car1, want, 0.01), "{car1:?} {want:?}");
    assert!(!close(car0, car1, 1.0));
    // True north turned with the frame: a bearing keeps its direction on
    // the ground (north0 + rotation ≈ north1, the convergence changing a
    // little over 600 m).
    let turned = north0 - f.rotation.to_degrees();
    assert!((north1 - turned).abs() < 0.05, "{north0} {north1} {turned}");
    // The scene on its own layer and the UI did not move.
    assert_eq!(
        app.world().get::<Transform>(portrait).unwrap().translation,
        Vec3::new(1.0, 2.0, 3.0)
    );
    assert_eq!(
        app.world().get::<Transform>(ui).unwrap().translation,
        Vec3::new(4.0, 5.0, 6.0)
    );
    assert_eq!(app.world().resource::<Seen>().0, vec![f]);
    // Riding on: no second rebase, the car keeps following the session.
    for d in [seam_d + 2500.0, seam_d + 4000.0, seam_d + 6000.0] {
        set_rider(&mut app, d);
        app.update();
        assert_eq!(app.world().resource::<DrawnFrame>().ride().rebases, 1);
    }
    // Back west: the frame returns only 2 km inside 32N.
    set_rider(&mut app, seam_d - 1900.0);
    app.update();
    assert_eq!(app.world().resource::<DrawnFrame>().ride().rebases, 1);
    set_rider(&mut app, seam_d - 2100.0);
    app.update();
    let d = app.world().resource::<DrawnFrame>();
    assert_eq!(d.ride().rebases, 2);
    assert_eq!(d.ride().member, 0);
    // Back in the session's metres (to rounding).
    let fs = d.from_session();
    assert!(fs.rotation.abs() < 1e-9 && fs.offset[0].hypot(fs.offset[1]) < 1e-3);
}

/// A world switch (a new set) starts in the session's metres again.
#[test]
fn a_new_world_starts_in_the_session_metres() {
    let mut d = DrawnFrame::default();
    let mut set = seam_world();
    let p = {
        let proj = west_proj();
        proj.project(LAT, lon_at(2500.0))
    };
    assert!(d.ride.follow(&mut set, p).is_some());
    assert!(!d.is_session());
    d.reset(3);
    assert!(d.is_session());
    assert_eq!(d.scene, 3);
}
