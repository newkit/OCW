//! The client's part of the steering debug log (spec 5.2.1 *Steering
//! debug log*, [`crate::steering_log`]): the line of the frame from the
//! client's state, the events it noted (junctions, paths, the plate's
//! link, device changes, reading gaps) and the header's facts. The shared
//! `ocw_ui::steering_log` writes them.

use super::ClientCore;
use crate::steering::{FULL_LOCK_DEG, MAX_LATERAL_G, WHEELBASE_M};
use crate::steering_log::{
    Event, GAP_S, Header, IntentLine, RateMeter, RiderLine, SteerSource, Tap, Tick,
};

impl ClientCore {
    /// Switches the log's tap on or off (events are kept only while on).
    pub fn set_steer_log(&mut self, on: bool) {
        self.steer_log.set_on(on);
        // The readings counted so far belong to no line.
        let _ = self.steer_device.steerer.take_sample_stats();
    }

    pub fn steer_log_on(&self) -> bool {
        self.steer_log.on()
    }

    pub fn steer_log_tap(&mut self) -> &mut Tap {
        &mut self.steer_log
    }

    /// The input systems say which manual input steered (keys, pad,
    /// touch).
    pub fn note_steer_input(&mut self, src: SteerSource) {
        self.steer_log.note_manual(src);
    }

    /// The Devices layer's word on the steering plate: connected,
    /// disconnected, failed (with the scan's signal, if known); the name
    /// goes into the log's header.
    pub fn note_steer_device(&mut self, name: &str, what: &str, rssi: Option<i16>) {
        self.steer_log.set_device(Some(name.to_owned()));
        if !self.steer_log.on() {
            return;
        }
        self.steer_log.push(Event {
            what: "device",
            text: format!("{name}: {what}"),
            rssi,
            value: None,
        });
    }

    /// Who steers now.
    pub fn steer_source(&self) -> SteerSource {
        if self.plate_steers() {
            SteerSource::Sterzo
        } else if self.autodrive() {
            SteerSource::Auto
        } else {
            self.steer_log.manual().unwrap_or(SteerSource::Lean)
        }
    }

    /// The log's line of this frame at app time `now_s`; a gap in the
    /// plate's readings (longer than [`GAP_S`]) is noted as an event.
    pub fn steer_log_tick(&mut self, now_s: f64, wall_ms: i64, rate: &mut RateMeter) -> Tick {
        let (n, max_dt) = self.steer_device.steerer.take_sample_stats();
        let hz = rate.feed(n, now_s);
        if max_dt > GAP_S {
            self.steer_log.push(Event {
                what: "gap",
                text: format!("no plate reading for {max_dt:.3} s"),
                rssi: None,
                value: Some(max_dt),
            });
        }
        let steerer = &self.steer_device.steerer;
        let out = steerer.output(now_s);
        let pred = self.predictor.state();
        let intent = match (self.steer_sent, self.steer_seq) {
            (Some(((lean_steering, value, wild, _rejoin), at)), seq) => Some(IntentLine {
                lean_steering,
                lean_mrad: if lean_steering { value } else { 0 },
                target_cm: if lean_steering { 0 } else { value },
                wild,
                seq,
                age_s: now_s - at,
            }),
            _ => None,
        };
        let own = self.free.as_ref().and_then(|f| f.own.as_ref());
        let edge = own
            .filter(|_| self.predictor.off_road().is_none())
            .and_then(|p| p.locate(pred.distance))
            .map(|(e, fwd, _)| (e, fwd));
        Tick {
            wall_ms,
            t: now_s,
            game: self.server_time_s(now_s),
            src: self.steer_source(),
            link: match out.link {
                crate::steering::SteerLink::Off => "off",
                crate::steering::SteerLink::Live => "live",
                crate::steering::SteerLink::Holding => "holding",
                crate::steering::SteerLink::Lost => "lost",
            },
            raw: steerer.raw(),
            centre: steerer.centre(),
            calibrated: steerer.calibration().is_some(),
            filt: steerer.smoothed(),
            wheel: out.delta_deg,
            n,
            max_dt,
            hz,
            lean: self.lean,
            target: if self.lean.is_none() {
                self.lateral_target
            } else {
                None
            },
            intent,
            pred: RiderLine::of(&pred),
            srv: self.confirmed.map(|(s, tick)| (RiderLine::of(&s), tick)),
            err: self.predictor.last_error(),
            edge,
            wild: self.wild,
            auto: self.autodrive(),
            held: self.steering_held(),
            free: self.is_free_ride(),
            route: !self.guidance_suspended()
                && (!self.is_free_ride() || own.is_some_and(|p| p.plan().is_some())),
            off_route: self.on_route().map(|on| !on),
            limit: self.lateral_limit().half,
            calibrating: steerer.calibrating(),
        }
    }

    /// The facts of the log's first line (the app fills in its name).
    pub fn steer_log_header(&self, app: &str, now_s: f64, wall_ms: i64) -> Header {
        let s = self.steer_device.steerer.settings();
        let info = self.steer_device.steerer.info();
        Header {
            wall_ms,
            t: now_s,
            app: app.to_owned(),
            device: self.steer_log.device().map(str::to_owned),
            serial: info.serial.map(|s| s.as_str().to_owned()),
            battery_pct: info.battery_pct,
            unlocked: info.unlocked,
            sensitivity_pct: s.sensitivity_pct,
            dead_zone_deg: s.dead_zone_deg,
            invert: s.invert,
            calibrations: self.steer_device.steerer.calibrations_text(),
            course: self.course_name().to_owned(),
            free_ride: self.is_free_ride(),
            wild: self.wild,
            autodrive: self.autodrive(),
            wheelbase_m: WHEELBASE_M,
            max_lateral_g: MAX_LATERAL_G,
            full_lock_deg: FULL_LOCK_DEG,
        }
    }
}
