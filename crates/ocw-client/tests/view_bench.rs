//! The client's per-frame cost (realism plan T4b): `ClientCore::view` and
//! `view::fill` on a free ride with 50 and 200 riders, and the handling of
//! a snapshot broadcast; the server is the in-memory one.
//!
//! `cargo test` runs the small smoke test; the numbers are `make
//! bench-tick` (`cargo test --release -p ocw-client --test view_bench --
//! --ignored --nocapture`).

use std::alloc::System;
use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ocw_client::client::ClientCore;
use ocw_client::view::{Notices, fill};
use ocw_core::{RiderProfile, SIM_DT};
use ocw_devices::DeviceEvent;
use ocw_render::RideView;
use ocw_server::{ConnectionId, Course, GameServer, ServerConfig};
use ocw_sim::FreeRideStart;
use ocw_world::bench_kit::{grid, median_p95, report_line};
use ocw_world::{RoadNetwork, Route};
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

struct Ride {
    server: GameServer,
    conn: ConnectionId,
    client: ClientCore,
    view: RideView,
    ticks: u64,
    frames: u64,
}

/// What the measured frames cost (µs).
#[derive(Default)]
struct Samples {
    view: Vec<f64>,
    fill: Vec<f64>,
    /// One per snapshot broadcast: all its messages.
    messages: Vec<f64>,
    /// Allocations of each frame's `view` and `fill` and `fill`'s bytes.
    view_allocs: Vec<f64>,
    fill_allocs: Vec<f64>,
    fill_bytes: Vec<f64>,
}

impl Ride {
    /// The own rider and `riders - 1` bots on the grid.
    fn new(riders: u32) -> Self {
        let net = Arc::new(RoadNetwork::new(grid(24, 200.0)).with_package_name("Bench grid"));
        let course = Course::FreeRide {
            net: net.clone(),
            start: FreeRideStart {
                edge: net.graph().edges.len() / 2,
                offset_m: 10.0,
                forward: true,
            },
        };
        let mut server = GameServer::new(
            course,
            ServerConfig {
                bots: riders - 1,
                collisions: true,
                real_epoch_ms: Some(1_750_000_000_000),
                weather_seed: Some(7),
                air_seed: Some(11),
                ..Default::default()
            },
        );
        let mut client = ClientCore::free_ride(net, "Ada Rider", RiderProfile::default());
        let conn = server.connect();
        for reply in server.handle(conn, &client.hello()) {
            client.on_server_message(&reply, 0.0);
        }
        assert!(client.rider_id().is_some(), "welcomed");
        Self {
            server,
            conn,
            client,
            view: RideView::new(Route::test_loop()),
            ticks: 0,
            frames: 0,
        }
    }

    /// One 60 Hz frame: the server ticks and prediction steps due, then the
    /// view as the apps fill it.
    fn frame(&mut self, out: &mut Samples) {
        self.frames += 1;
        let now = self.frames as f64 / 60.0;
        while (self.ticks + 1) as f64 * SIM_DT <= now {
            self.ticks += 1;
            let t = self.ticks as f64 * SIM_DT;
            if self.ticks.is_multiple_of(12) {
                let sample = self.client.on_device_event(DeviceEvent::Power {
                    watts: 210.0,
                    cadence_rpm: Some(85.0),
                    timestamp: Duration::from_secs_f64(t),
                });
                if let Some(sample) = sample {
                    for r in self.server.handle(self.conn, &sample) {
                        self.client.on_server_message(&r, t);
                    }
                }
            }
            let mut msgs = self.server.tick();
            msgs.extend(
                self.server
                    .take_directed()
                    .into_iter()
                    .filter(|(c, _)| *c == self.conn)
                    .map(|(_, m)| m),
            );
            if !msgs.is_empty() {
                let start = Instant::now();
                for m in &msgs {
                    self.client.on_server_message(m, t);
                }
                if self.ticks.is_multiple_of(5) {
                    out.messages.push(start.elapsed().as_secs_f64() * 1e6);
                }
            }
            self.client.predict_step();
        }
        let alpha = ((now - self.ticks as f64 * SIM_DT) / SIM_DT).clamp(0.0, 1.0);
        let region = Region::new(ALLOCATOR);
        let start = Instant::now();
        let riders = self.client.view(now, alpha);
        let us = start.elapsed().as_secs_f64() * 1e6;
        out.view_allocs.push(allocations(&region).0);
        out.view.push(us);
        black_box(riders);
        let region = Region::new(ALLOCATOR);
        let start = Instant::now();
        fill(
            &mut self.view,
            &self.client,
            now,
            now,
            alpha,
            Notices::default(),
            false,
        );
        let us = start.elapsed().as_secs_f64() * 1e6;
        let (n, bytes) = allocations(&region);
        out.fill.push(us);
        out.fill_allocs.push(n);
        out.fill_bytes.push(bytes);
        black_box(&self.view);
    }

    fn run(&mut self, riders: u32, warmup: u32, frames: u32) -> Vec<String> {
        let mut unmeasured = Samples::default();
        for _ in 0..warmup {
            self.frame(&mut unmeasured);
        }
        let mut s = Samples::default();
        for _ in 0..frames {
            self.frame(&mut s);
        }
        let median = |v: &[f64]| median_p95(v).0;
        let view = [("allocs_per_frame", median(&s.view_allocs))];
        let fill = [
            ("allocs_per_frame", median(&s.fill_allocs)),
            ("alloc_bytes_per_frame", median(&s.fill_bytes)),
        ];
        vec![
            report_line("client", "view", riders, 1, &s.view, &view),
            report_line("client", "view-fill", riders, 1, &s.fill, &fill),
            report_line("client", "snapshot-messages", riders, 1, &s.messages, &[]),
        ]
    }
}

/// Most allocations of a frame's `view::fill` in a free ride, riders and
/// paths known.
const FILL_ALLOCS: f64 = 20.0;

#[test]
fn smoke() {
    let mut r = Ride::new(8);
    let lines = r.run(8, 60, 60);
    assert_eq!(lines.len(), 3);
    assert_eq!(r.view.riders.len(), 8, "every rider is in the view");
    // The frames use the last one's memory (realism plan O7): with 50
    // riders a frame took 160 allocations before, now a handful whatever
    // the number of riders.
    let mut r = Ride::new(50);
    let mut s = Samples::default();
    for _ in 0..120 {
        r.frame(&mut s);
    }
    let settled = &s.fill_allocs[60..];
    let (median, _) = median_p95(settled);
    assert!(median <= FILL_ALLOCS, "{median} allocations a frame");
}

#[test]
#[ignore = "a bench: make bench-tick"]
fn bench() {
    for riders in [50, 200] {
        let mut r = Ride::new(riders);
        // A minute of riding, then 20 s measured.
        for line in r.run(riders, 3600, 1200) {
            println!("{line}");
        }
        assert_eq!(r.view.riders.len(), riders as usize);
    }
}
