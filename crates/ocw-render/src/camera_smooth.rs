//! The chase camera's smoothness (spec 11.4.2 *1.*, row *Camera*; S1;
//! `ocw_client::motion::camera` re-exports it – it lives here so the
//! camera tests of this crate measure the real `follow` system):
//! how far the eye steps in a frame beyond the rider's own movement, and
//! how fast the view direction turns and that turn changes. Fed with the
//! eye, the view direction and the rider's place per drawn frame (the
//! camera tests of `ocw-render` drive the real `follow` system on a fake
//! frame clock).

/// The window of the turn rate's change (s; as
/// `ocw_client::motion::ride::DERIVATIVE_WINDOW_S`).
pub const DERIVATIVE_WINDOW_S: f64 = 0.1;

/// The `q` quantile (0 … 1) of `v` by nearest rank (0 when empty).
fn quantile(v: &[f64], q: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s: Vec<f64> = v.to_vec();
    s.sort_by(f64::total_cmp);
    let rank = ((q.clamp(0.0, 1.0) * s.len() as f64).ceil() as usize).clamp(1, s.len());
    s[rank - 1]
}

/// No eye step beyond the rider's own movement (and the camera's own
/// smooth swing around it) larger than this per frame (m).
pub const CAMERA_STEP_M: f64 = 0.1;
/// The view turns at most this fast at riding speed (rad/s) …
pub const CAMERA_TURN: f64 = 1.0;
/// … and that turn changes at most this fast (rad/s²), except a U-turn
/// loop or a teleport.
pub const CAMERA_TURN_ACCEL: f64 = 3.0;

/// One drawn frame of the camera.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CameraSample {
    pub at_s: f64,
    pub eye: [f64; 3],
    /// The view direction (any length but 0).
    pub look: [f64; 3],
    /// The followed rider's drawn place.
    pub rider: [f64; 3],
    /// A designed jump (teleport, restart, mode switch): not counted.
    pub jump: bool,
}

/// What a [`CameraTrack`] measured (after the warm-up).
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
pub struct CameraMeasures {
    pub frames: usize,
    /// The largest eye step in one frame beyond the rider's movement and
    /// the camera's own smooth movement around it (m), and when.
    pub step_max_m: f64,
    pub step_max_at_s: f64,
    /// The view's turn rate (rad/s): p99 and max.
    pub turn_p99: f64,
    pub turn_max: f64,
    /// Its change (rad/s²): p99 and max.
    pub turn_accel_p99: f64,
    pub turn_accel_max: f64,
}

impl CameraMeasures {
    /// The rules of 11.4.2 broken, in words (empty: it passes). The turn
    /// limits apply to the maxima; `except_turns` leaves them out (a
    /// U-turn loop).
    pub fn check(&self, except_turns: bool) -> Vec<String> {
        let mut out = Vec::new();
        if self.step_max_m > CAMERA_STEP_M {
            out.push(format!(
                "camera step {:.3} m > {CAMERA_STEP_M} at {:.2} s",
                self.step_max_m, self.step_max_at_s
            ));
        }
        if !except_turns {
            if self.turn_max > CAMERA_TURN {
                out.push(format!(
                    "camera turn {:.3} rad/s > {CAMERA_TURN}",
                    self.turn_max
                ));
            }
            if self.turn_accel_max > CAMERA_TURN_ACCEL {
                out.push(format!(
                    "camera turn accel {:.3} rad/s² > {CAMERA_TURN_ACCEL}",
                    self.turn_accel_max
                ));
            }
        }
        out
    }
}

/// The camera's frames (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct CameraTrack {
    frames: Vec<CameraSample>,
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn len(a: [f64; 3]) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

/// The angle between two directions (rad).
fn angle(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (la, lb) = (len(a), len(b));
    if la == 0.0 || lb == 0.0 {
        return 0.0;
    }
    let dot = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]) / (la * lb);
    // atan2 of the cross and the dot: exact for small angles.
    let c = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    (len(c) / (la * lb)).atan2(dot)
}

impl CameraTrack {
    pub fn push(&mut self, s: CameraSample) {
        if self.frames.last().is_some_and(|l| s.at_s <= l.at_s) {
            return;
        }
        self.frames.push(s);
    }

    pub fn measures(&self, warmup_s: f64) -> CameraMeasures {
        let f = &self.frames;
        let mut m = CameraMeasures::default();
        let Some(first) = f.first() else {
            return m;
        };
        let start = first.at_s + warmup_s;
        let w = DERIVATIVE_WINDOW_S;
        let back = |i: usize| -> Option<usize> {
            let j = f
                .partition_point(|x| x.at_s <= f[i].at_s - w + 1e-9)
                .checked_sub(1)?;
            (j < i).then_some(j)
        };
        let jumps: Vec<f64> = f.iter().filter(|s| s.jump).map(|s| s.at_s).collect();
        let near_jump = |t: f64| jumps.iter().any(|j| t >= *j && t - j < 2.0 * w + 1e-9);
        let turn: Vec<Option<f64>> = (0..f.len())
            .map(|i| {
                let j = back(i)?;
                Some(angle(f[j].look, f[i].look) / (f[i].at_s - f[j].at_s))
            })
            .collect();
        let (mut turns, mut accels) = (vec![], vec![]);
        for i in 0..f.len() {
            let s = f[i];
            if s.at_s < start {
                continue;
            }
            m.frames += 1;
            // The step: where the eye is around the rider, against where
            // its own smooth movement around the rider (the swing through
            // a turn, the lag of the smoothing) would have put it – the
            // smaller miss of the last two frames' movement, so a step
            // counts in its own frame only. Frame-rate independent: a
            // steady swing is no step at 25 fps either.
            if i >= 3 && !near_jump(s.at_s) && !f[i - 1].jump && !f[i - 2].jump {
                let rel = |x: &CameraSample| sub(x.eye, x.rider);
                let now = rel(&s);
                let last = rel(&f[i - 1]);
                let dt = s.at_s - f[i - 1].at_s;
                let miss = |k: usize| {
                    let (p, q) = (&f[i - 1 - k], &f[i - k]);
                    let span = q.at_s - p.at_s;
                    let v = sub(rel(q), rel(p));
                    let guess = [
                        last[0] + v[0] / span * dt,
                        last[1] + v[1] / span * dt,
                        last[2] + v[2] / span * dt,
                    ];
                    len(sub(now, guess))
                };
                let step = miss(1).min(miss(2));
                if step > m.step_max_m {
                    m.step_max_m = step;
                    m.step_max_at_s = s.at_s;
                }
            }
            if near_jump(s.at_s) {
                continue;
            }
            if let Some(r) = turn[i] {
                turns.push(r);
                if let Some(j) = back(i)
                    && let Some(q) = turn[j]
                {
                    // The turn rate is a magnitude; its change is the
                    // change of the magnitude (a steady turn has none).
                    accels.push((r - q).abs() / (s.at_s - f[j].at_s));
                }
            }
        }
        m.turn_p99 = quantile(&turns, 0.99);
        m.turn_max = turns.iter().copied().fold(0.0, f64::max);
        m.turn_accel_p99 = quantile(&accels, 0.99);
        m.turn_accel_max = accels.iter().copied().fold(0.0, f64::max);
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera 6 m behind and 2 m above a rider riding a circle of
    /// radius `r` at `v`, looking along the path.
    fn circle(r: f64, v: f64, t: f64) -> CameraSample {
        let a = v * t / r;
        let rider = [r * a.sin(), 0.0, r * (1.0 - a.cos())];
        let dir = [a.cos(), 0.0, a.sin()];
        CameraSample {
            at_s: t,
            eye: [rider[0] - 6.0 * dir[0], 2.0, rider[2] - 6.0 * dir[2]],
            look: dir,
            rider,
            jump: false,
        }
    }

    #[test]
    fn a_camera_riding_with_the_rider_is_smooth() {
        let mut c = CameraTrack::default();
        for i in 0..=1800 {
            c.push(circle(100.0, 10.0, f64::from(i) / 60.0));
        }
        let m = c.measures(5.0);
        // Turning at v / r = 0.1 rad/s, steadily.
        assert!((m.turn_p99 - 0.1).abs() < 1e-6, "{m:?}");
        assert!(m.turn_accel_max < 1e-6, "{m:?}");
        // The eye swings with the turn (1 cm a frame), steadily: no step.
        assert!(m.step_max_m < 1e-3, "{m:?}");
        assert!(m.check(false).is_empty());
    }

    #[test]
    fn a_camera_jump_and_a_whip_are_found() {
        let mut c = CameraTrack::default();
        for i in 0..=1800 {
            let t = f64::from(i) / 60.0;
            let mut s = circle(100.0, 10.0, t);
            if i >= 900 {
                s.eye[1] += 0.5;
            }
            if (1200..1206).contains(&i) {
                // A 0.3 rad whip of the view over 0.1 s.
                s.look[1] = 0.3 * f64::from(i - 1199) / 6.0;
            }
            c.push(s);
        }
        let m = c.measures(5.0);
        assert!((m.step_max_m - 0.5).abs() < 1e-3, "{m:?}");
        assert!((m.step_max_at_s - 15.0).abs() < 0.02, "{m:?}");
        assert!(m.turn_max > CAMERA_TURN, "{m:?}");
        let broken = m.check(false);
        assert_eq!(broken.len(), 3, "{broken:?}");
        assert_eq!(m.check(true).len(), 1);
    }

    #[test]
    fn a_marked_jump_is_not_counted() {
        let mut c = CameraTrack::default();
        for i in 0..=1800 {
            let t = f64::from(i) / 60.0;
            let mut s = circle(100.0, 10.0, t);
            if i >= 900 {
                s.eye[0] += 300.0;
                s.rider[0] += 300.0;
                s.look = [0.0, 0.0, 1.0];
            }
            s.jump = i == 900;
            c.push(s);
        }
        let m = c.measures(5.0);
        assert!(m.step_max_m < 1e-3, "{m:?}");
        assert!(m.turn_max < 0.2, "{m:?}");
    }

    // ---- The real chase camera (`crate::camera::follow`) on a fake
    // frame clock (spec 11.4.2 S3, the camera rows). ----

    use crate::camera::{
        CameraFocus, CameraMode, CameraObstacles, CameraOrbit, CameraTilt, FollowCamera,
    };
    use crate::{RideView, RiderView};
    use bevy::prelude::*;
    use ocw_core::RiderId;
    use ocw_world::Route;

    /// A road: 200 m east, a hairpin of radius 15 m (points every metre),
    /// 200 m back west; flat.
    fn hairpin_road() -> Route {
        let mut pts: Vec<[f64; 3]> = (0..200).map(|i| [f64::from(i), 0.0, 0.0]).collect();
        let r = 15.0;
        let n = (std::f64::consts::PI * r).round() as i32;
        for i in 0..=n {
            let a = std::f64::consts::PI * f64::from(i) / f64::from(n);
            pts.push([200.0 + r * a.sin(), 0.0, r - r * a.cos()]);
        }
        for i in 1..200 {
            pts.push([200.0 - f64::from(i), 0.0, 2.0 * r]);
        }
        Route::from_points("hairpin", "Hairpin", pts, false, 6.0).unwrap()
    }

    /// Frame times of a clock: fixed `hz`, or (`hz` = 0) a jittery one
    /// between 45 and 75 fps (seeded).
    fn frame_times(hz: f64, n: usize) -> Vec<f64> {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        (0..n)
            .map(|_| {
                if hz > 0.0 {
                    1.0 / hz
                } else {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    1.0 / (45.0 + 30.0 * (seed % 10_000) as f64 / 10_000.0)
                }
            })
            .collect()
    }

    /// Rides the road at `speed` with the real `follow` system, frame by
    /// frame at the clock's times; `jump_at_s`: a teleport 150 m ahead
    /// then. Returns the camera's frames.
    fn ride_camera(hz: f64, speed: f64, secs: f64, jump_at_s: Option<f64>) -> CameraTrack {
        let route = hairpin_road();
        let mut view = RideView::new(route.clone());
        view.riders.push(RiderView {
            id: RiderId(1),
            name: "Ada Rider".into(),
            state: ocw_sim::RiderState {
                distance: 20.0,
                speed,
                ..Default::default()
            },
            power_w: 200.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(view)
            .insert_resource(CameraTilt::default())
            .init_resource::<CameraMode>()
            .init_resource::<CameraOrbit>()
            .init_resource::<CameraObstacles>()
            .init_resource::<CameraFocus>()
            .add_systems(Update, crate::camera::follow);
        let cam = app
            .world_mut()
            .spawn((Transform::from_xyz(0.0, 3.0, 0.0), FollowCamera))
            .id();
        let mut track = CameraTrack::default();
        let (mut t, mut d) = (0.0, 20.0);
        let mut jumped = false;
        let times = frame_times(hz, (secs * 80.0) as usize);
        for dt in times {
            if t >= secs {
                break;
            }
            t += dt;
            d += speed * dt;
            let jump = jump_at_s.is_some_and(|j| t >= j) && !jumped;
            if jump {
                jumped = true;
                d += 150.0;
            }
            app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_secs_f64(dt),
            ));
            app.world_mut().resource_mut::<RideView>().riders[0]
                .state
                .distance = d;
            app.update();
            let tr = *app.world().get::<Transform>(cam).unwrap();
            let f = tr.forward().as_vec3();
            let e = tr.translation;
            track.push(CameraSample {
                at_s: t,
                eye: [f64::from(e.x), f64::from(e.y), f64::from(e.z)],
                look: [f64::from(f.x), f64::from(f.y), f64::from(f.z)],
                rider: route.sample(d).offset_position(0.0),
                jump,
            });
        }
        track
    }

    /// Through a 15 m hairpin at riding speed the chase camera moves with
    /// the rider (no step beyond its movement) and turns no faster than
    /// the limits, at 25, 30, 60 fps and on a jittery clock; a teleport
    /// is a marked jump. The numbers are printed for the record
    /// (`cargo test -p ocw-render camera_smooth -- --nocapture`).
    #[test]
    fn the_chase_camera_is_smooth_through_a_hairpin_at_any_frame_rate() {
        let mut turns = Vec::new();
        for hz in [25.0, 30.0, 60.0, 0.0] {
            // 8 m/s (29 km/h) reaches the hairpin at 22 s, out at 28 s.
            let m = ride_camera(hz, 8.0, 45.0, None).measures(2.0);
            eprintln!(
                "CAMERA {hz:>4} fps: step max {:.4} m at {:.1} s, turn p99 {:.3} max {:.3} rad/s, turn accel p99 {:.3} max {:.3} rad/s²",
                m.step_max_m,
                m.step_max_at_s,
                m.turn_p99,
                m.turn_max,
                m.turn_accel_p99,
                m.turn_accel_max
            );
            let broken = m.check(false);
            assert!(broken.is_empty(), "{hz} fps: {broken:?} {m:?}");
            turns.push(m.turn_max);
        }
        // The same turn at any frame rate (within 20 %).
        let (lo, hi) = turns
            .iter()
            .fold((f64::MAX, 0.0f64), |(a, b), t| (a.min(*t), b.max(*t)));
        assert!(hi <= lo * 1.2, "{turns:?}");
    }

    /// A teleport snaps the camera (a marked jump, not counted) and it is
    /// smooth again right after.
    #[test]
    fn the_chase_camera_snaps_on_a_teleport_and_is_smooth_after() {
        let m = ride_camera(60.0, 8.0, 15.0, Some(8.0)).measures(2.0);
        eprintln!("CAMERA teleport: {m:?}");
        assert!(m.check(false).is_empty(), "{:?} {m:?}", m.check(false));
    }
}
