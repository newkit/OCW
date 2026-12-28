//! The riders' per-frame cost on the CPU (realism plan T4b): the riders
//! plugin's systems (`riders::animate` with `sync_riders`, `lod_shadows`
//! and the transform propagation of their parts) in a headless app with 50
//! and 200 varied avatars, no GPU. Against the same app without riders.
//!
//! `cargo test` runs the small smoke test; the numbers are `make
//! bench-tick` (`cargo test --release -p ocw-render --test animate_bench
//! -- --ignored --nocapture`).

use std::alloc::System;
use std::time::{Duration, Instant};

use bevy::asset::AssetPlugin;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy::transform::TransformPlugin;
use ocw_core::{ProfileId, RiderId, RiderLook, looks};
use ocw_render::camera::FollowCamera;
use ocw_render::console::ConsoleCorePlugin;
use ocw_render::gear::GearMaterial;
use ocw_render::ragdoll::RagdollPlugin;
use ocw_render::riders::{Avatar, RidersPlugin};
use ocw_render::sky::{SkyMode, SkyPlugin, SkySettings, SkyView, Sun};
use ocw_render::{RideView, RiderView};
use ocw_world::Route;
use ocw_world::bench_kit::{median_p95, report_line};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

/// The system allocator with its calls counted: what a frame allocates
/// (realism plan O7).
#[global_allocator]
static ALLOCATOR: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

/// The allocations of a region (calls that take or grow memory) and their
/// bytes.
fn allocations(r: &Region<'_, System>) -> (f64, f64) {
    let c = r.change();
    (
        (c.allocations + c.reallocations) as f64,
        c.bytes_allocated as f64,
    )
}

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

/// µs and allocations of `frames` updates after `warmup` (the first builds
/// the avatars).
fn frames(app: &mut App, warmup: u32, frames: u32) -> (Vec<f64>, Vec<f64>) {
    let mut out = (Vec::new(), Vec::new());
    for k in 0..warmup + frames {
        for r in &mut app.world_mut().resource_mut::<RideView>().riders {
            r.state.distance += r.state.speed * FRAME_S;
        }
        let region = Region::new(ALLOCATOR);
        let start = Instant::now();
        app.update();
        if k >= warmup {
            let us = start.elapsed().as_secs_f64() * 1e6;
            let allocs = allocations(&region).0;
            out.0.push(us);
            out.1.push(allocs);
        }
    }
    out
}

fn avatars(app: &mut App) -> usize {
    app.world_mut().query::<&Avatar>().iter(app.world()).count()
}

/// The same with the sky and its lamps, at `hour` of a June day.
fn sky_app(n: u32, hour: u32) -> App {
    let mut app = app(n);
    let zone = ocw_sky::Zone::get("Europe/Vaduz").unwrap();
    let (ms, _) = zone.instant((2026, 6, 21), (hour, 50, 0)).unwrap();
    let sky = ocw_sky::Sky::at(ms, &zone, ocw_sky::zone::DEFAULT_PLACE, 0.1);
    app.world_mut().resource_mut::<RideView>().sky = Some(SkyView {
        hud: sky.hud_clock(),
        sky,
    });
    app.insert_resource(GlobalAmbientLight::default())
        .insert_resource(ClearColor::default())
        .add_plugins((ConsoleCorePlugin, SkyPlugin));
    app.world_mut().resource_mut::<SkySettings>().mode = SkyMode::Simple;
    app.world_mut()
        .spawn((Sun, DirectionalLight::default(), Transform::default()));
    app
}

/// A scene of `entities` still things on 500 parents (tiles) with the
/// ragdolls' physics and no fall: the µs of the 50 Hz schedule's steps.
fn physics_steps(entities: u32, steps: u32) -> Vec<f64> {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, TransformPlugin, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .init_asset::<GearMaterial>()
        .insert_resource(RideView::new(Route::test_loop()))
        .add_plugins((RidersPlugin, RagdollPlugin));
    for tile in 0..500 {
        let at = Transform::from_xyz(tile as f32 * 50.0, 0.0, 0.0);
        app.world_mut().spawn(at).with_children(|c| {
            for i in 0..entities / 500 {
                c.spawn(Transform::from_xyz(0.0, i as f32, 1.0));
            }
        });
    }
    app.finish();
    app.cleanup();
    app.update();
    let mut out = Vec::new();
    for k in 0..steps + 20 {
        let start = Instant::now();
        app.world_mut().run_schedule(FixedPostUpdate);
        if k >= 20 {
            out.push(start.elapsed().as_secs_f64() * 1e6);
        }
    }
    out
}

#[test]
fn smoke() {
    assert_eq!(physics_steps(1000, 2).len(), 2);
    let mut a = sky_app(2, 23);
    assert_eq!(frames(&mut a, 2, 3).0.len(), 3);
    let mut a = app(4);
    assert_eq!(frames(&mut a, 2, 3).0.len(), 3);
    assert_eq!(avatars(&mut a), 4);
}

#[test]
#[ignore = "a bench: make bench-tick"]
fn bench() {
    let (empty, allocs) = frames(&mut app(0), 60, 600);
    let (base, _) = median_p95(&empty);
    let extra = [("allocs_per_frame", median_p95(&allocs).0)];
    println!(
        "{}",
        report_line("render", "no-riders", 0, 0, &empty, &extra)
    );
    for n in [50, 200] {
        let mut a = app(n);
        let (us, allocs) = frames(&mut a, 60, 600);
        assert_eq!(avatars(&mut a), n as usize);
        let (median, _) = median_p95(&us);
        let extra = [
            ("over_no_riders_us", (median - base).max(0.0)),
            ("allocs_per_frame", median_p95(&allocs).0),
        ];
        println!(
            "{}",
            report_line("render", "riders-update", n, 0, &us, &extra)
        );
    }
    for n in [50, 200] {
        for (case, hour) in [("riders-sky-day", 13), ("riders-sky-night", 23)] {
            let (us, allocs) = frames(&mut sky_app(n, hour), 60, 600);
            let extra = [("allocs_per_frame", median_p95(&allocs).0)];
            println!("{}", report_line("render", case, n, 0, &us, &extra));
        }
    }
    let us = physics_steps(23_000, 500);
    println!(
        "{}",
        report_line("render", "fixed-step-no-fall", 0, 0, &us, &[])
    );
}
