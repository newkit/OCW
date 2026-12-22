//! The riders' per-frame cost on the CPU (realism plan T4b): the riders
//! plugin's systems (`riders::animate` with `sync_riders`, `lod_shadows`
//! and the transform propagation of their parts) in a headless app with 50
//! and 200 varied avatars, no GPU. Against the same app without riders.
//!
//! `cargo test` runs the small smoke test; the numbers are `make
//! bench-tick` (`cargo test --release -p ocw-render --test animate_bench
//! -- --ignored --nocapture`).

use std::time::{Duration, Instant};

use bevy::asset::AssetPlugin;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy::transform::TransformPlugin;
use ocw_core::{ProfileId, RiderId, RiderLook, looks};
use ocw_render::camera::FollowCamera;
use ocw_render::gear::GearMaterial;
use ocw_render::riders::{Avatar, RidersPlugin};
use ocw_render::{RideView, RiderView};
use ocw_world::Route;
use ocw_world::bench_kit::{median_p95, report_line};

const FRAME_S: f64 = 1.0 / 60.0;

/// `n` riders 5 m apart, each with its own seeded look and a bike type.
fn riders(n: u32) -> Vec<RiderView> {
    (0..n)
        .map(|i| RiderView {
            id: RiderId(i + 1),
            name: format!("Ada Rider {}", i + 1),
            state: ocw_sim::RiderState {
                distance: 10.0 + 5.0 * f64::from(i),
                lateral_offset: f64::from(i % 3) - 1.0,
                speed: 7.0 + f64::from(i % 5),
                ..Default::default()
            },
            power_w: 120.0 + f64::from(i % 23) * 10.0,
            cadence_rpm: Some(70.0 + f64::from(i % 30)),
            heart_rate_bpm: None,
            is_local: i == 0,
            bike: ProfileId::ALL[i as usize % ProfileId::ALL.len()],
            look: Some(looks::wear(
                RiderLook::default(),
                looks::person(u64::from(i), i % 2 == 0),
            )),
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        })
        .collect()
}

/// The headless app, with the camera in the middle of the field (riders
/// near it are posed, the far ones only move).
fn app(n: u32) -> App {
    let mut view = RideView::new(Route::test_loop());
    view.riders = riders(n);
    let middle = view.route.sample(10.0 + 2.5 * f64::from(n)).position;
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, TransformPlugin, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .init_asset::<GearMaterial>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            FRAME_S,
        )))
        .insert_resource(view)
        .add_plugins(RidersPlugin);
    let eye = Vec3::new(middle[0] as f32, middle[1] as f32 + 2.0, middle[2] as f32);
    let camera = Transform::from_translation(eye);
    app.world_mut()
        .spawn((FollowCamera, camera, GlobalTransform::from(camera)));
    app
}

/// µs of `frames` updates after `warmup` (the first builds the avatars).
fn frames(app: &mut App, warmup: u32, frames: u32) -> Vec<f64> {
    let mut out = Vec::new();
    for k in 0..warmup + frames {
        for r in &mut app.world_mut().resource_mut::<RideView>().riders {
            r.state.distance += r.state.speed * FRAME_S;
        }
        let start = Instant::now();
        app.update();
        if k >= warmup {
            out.push(start.elapsed().as_secs_f64() * 1e6);
        }
    }
    out
}

fn avatars(app: &mut App) -> usize {
    app.world_mut().query::<&Avatar>().iter(app.world()).count()
}

#[test]
fn smoke() {
    let mut a = app(4);
    assert_eq!(frames(&mut a, 2, 3).len(), 3);
    assert_eq!(avatars(&mut a), 4);
}

#[test]
#[ignore = "a bench: make bench-tick"]
fn bench() {
    let empty = frames(&mut app(0), 60, 600);
    println!("{}", report_line("render", "no-riders", 0, 0, &empty, &[]));
    let (base, _) = median_p95(&empty);
    for n in [50, 200] {
        let mut a = app(n);
        let us = frames(&mut a, 60, 600);
        assert_eq!(avatars(&mut a), n as usize);
        let (median, _) = median_p95(&us);
        let extra = [("over_no_riders_us", (median - base).max(0.0))];
        println!(
            "{}",
            report_line("render", "riders-update", n, 0, &us, &extra)
        );
    }
}
