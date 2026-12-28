//! Observe the backend queues where OCW drains them, before it filters
//! inactive sources. Only transport, link transitions and timing leave here.

use std::time::{Duration, Instant};

use ocw_diagnostics::Recording;
use serde_json::json;

use super::{AntDeviceId, DeviceEvent, Devices, Link, is_reading};

#[derive(Default)]
pub(super) struct Samples {
    generation: u64,
    last: Option<Instant>,
    last_ble: Option<Instant>,
    readings: [u64; 3],
    poll_max: Duration,
    disconnected: u64,
    failed: u64,
}

const TRANSPORT: [&str; 3] = ["virtual", "ant", "ble"];

fn transport(id: Option<&str>) -> usize {
    match id {
        None => 0,
        Some(id) if AntDeviceId::parse(id).is_some() => 1,
        Some(_) => 2,
    }
}

impl Samples {
    fn begin(&mut self, r: Recording) {
        if self.generation != r.generation() {
            *self = Self {
                generation: r.generation(),
                ..Self::default()
            };
        }
    }

    pub(super) fn received(&mut self, r: Recording, id: Option<&str>, event: &DeviceEvent) {
        self.begin(r);
        let i = transport(id);
        if is_reading(event) {
            self.readings[i] += 1;
            if i == 2 {
                self.last_ble = Some(Instant::now());
            }
            return;
        }
        let status = match event {
            DeviceEvent::Connected { .. } => "connected",
            DeviceEvent::Disconnected => {
                self.disconnected += 1;
                "disconnected"
            }
            DeviceEvent::Failed { .. } => {
                self.failed += 1;
                "failed"
            }
            _ => return,
        };
        r.event(
            "device_link",
            json!({"transport": TRANSPORT[i], "status": status}),
        );
    }

    pub(super) fn report(&mut self, r: Recording, started: Instant, devices: &mut Devices) {
        self.begin(r);
        self.poll_max = self.poll_max.max(started.elapsed());
        if self
            .last
            .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        let mut connected = [0; 3];
        let mut reconnecting = 0;
        for device in devices.running() {
            match device.link {
                Link::Connected(_) => connected[transport(device.id.as_deref())] += 1,
                Link::Reconnecting | Link::Failed(_) => reconnecting += 1,
                _ => {}
            }
        }
        r.event(
            "devices",
            json!({
                "virtual_connected": connected[0], "ant_connected": connected[1],
                "ble_connected": connected[2], "reconnecting": reconnecting,
                "scanning": devices.scan.is_some(), "ble_error": devices.ble_error.is_some(),
                "virtual_samples": self.readings[0], "ant_samples": self.readings[1],
                "ble_samples": self.readings[2],
                "ble_age_ms": self.last_ble.map(|t| t.elapsed().as_millis()),
                "disconnects": self.disconnected, "failures": self.failed,
                "poll_max_us": self.poll_max.as_micros(),
            }),
        );
        self.last = Some(Instant::now());
        self.poll_max = Duration::ZERO;
    }
}
