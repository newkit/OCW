//! Pure keyboard and gamepad logic of the ride controls (spec §3.2.2):
//! power ramps, steering and lean ramps, junction keys, trigger rest
//! values, the keyboard power ([`KeyThrottle`]). The Bevy systems that
//! read the keys live in the apps (`apps/desktop/src/input.rs`,
//! `apps/web`); this module is shared. [`touch`]: touch steering by the
//! screen's halves (spec §3.2.3; its Bevy glue is `ocw_ui::touch`).

use crate::client::ClientCore;

pub mod haptics;
pub mod power_zones;
pub mod touch;

/// Free ride: what the junction keys do this frame (spec 2.2.1, 3.2.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JunctionKey {
    /// Not a junction key: steer as usual.
    None,
    /// Turn the exit selection this many exits clockwise (negative:
    /// counterclockwise).
    Select(i32),
}

/// The junction keys of one frame: exit left (default Delete or Q, the
/// D-pad left) turns the choice counterclockwise around the junction,
/// exit right (Page Down or E, the D-pad right) clockwise, wrapping
/// around (`ClientCore::turn`, spec 2.2.1, 2026-12-20), at any time and
/// in every steering mode. ← / → are never
/// junction keys: they only steer (spec 3.2.5, 2026-11-21: "the cursor
/// keys are double used").
pub fn junction_key(left: bool, right: bool) -> JunctionKey {
    match i32::from(right) - i32::from(left) {
        0 => JunctionKey::None,
        steps => JunctionKey::Select(steps),
    }
}

/// Power added by each press of ↑.
pub const POWER_STEP_W: f64 = 25.0;
/// Power rise per second while ↑ is held.
pub const POWER_RAMP_W_PER_S: f64 = 250.0;
/// Highest keyboard power reachable with ↑.
pub const MAX_KEY_POWER_W: f64 = 1000.0;
/// Power taken by a tap on the screen's bottom zone (as the former touch
/// − button).
pub const SLOWER_STEP_W: f64 = 10.0;
/// Minimum time between power updates while ↑ is held.
pub const KEY_SEND_INTERVAL_S: f64 = 0.1;

/// New power target after `dt` seconds: `pressed` = ↑ went down this frame
/// (a step), `held` = ↑ is down (a ramp).
pub fn ramp(watts: f64, pressed: bool, held: bool, dt: f64) -> f64 {
    let step = if pressed { POWER_STEP_W } else { 0.0 };
    let rise = if held { POWER_RAMP_W_PER_S * dt } else { 0.0 };
    if step + rise == 0.0 {
        return watts;
    }
    (watts + step + rise).min(MAX_KEY_POWER_W.max(watts))
}

/// How fast the autodrive line moves while an arrow key is held, in m/s.
pub const LINE_KEY_RATE_MPS: f64 = 2.0;
/// Gamepad stick values below this are treated as centred.
pub const STICK_DEAD_ZONE: f32 = 0.08;

/// Lean (rad) for a gamepad stick deflection (−1 … 1): proportional, so
/// a centred stick rides upright.
pub fn stick_lean(x: f32) -> f64 {
    let x = if x.abs() < STICK_DEAD_ZONE {
        0.0
    } else {
        x.clamp(-1.0, 1.0)
    };
    f64::from(x) * ocw_sim::physics::MAX_STEER_LEAN
}

/// How fast the lean changes while an arrow key is held, in rad/s (~23°/s).
pub const LEAN_KEY_RATE: f64 = 0.4;

/// How long a held arrow key keeps the rider upright when the lean comes
/// back through it, before it leans on to the other side (s).
pub const LEAN_UPRIGHT_PAUSE_S: f64 = 0.3;

/// New lean (rad) after `dt` with the arrow key direction `dir`. Bringing
/// the lean back through upright stops there for [`LEAN_UPRIGHT_PAUSE_S`]
/// (`pause`: the time left), so straightening up is easy; held longer, it
/// leans on to the other side. Releasing the keys ends the pause.
pub fn lean_ramp(lean: f64, dir: f64, pause: &mut f64, dt: f64) -> f64 {
    if dir == 0.0 {
        *pause = 0.0;
        return lean;
    }
    if *pause > 0.0 {
        *pause -= dt;
        return lean;
    }
    let max = ocw_sim::physics::MAX_STEER_LEAN;
    let next = (lean + dir * LEAN_KEY_RATE * dt).clamp(-max, max);
    if lean != 0.0 && (next == 0.0 || next.signum() != lean.signum()) {
        *pause = LEAN_UPRIGHT_PAUSE_S;
        return 0.0;
    }
    next
}

/// Steering direction from the arrow keys: −1 left, +1 right, 0 none.
pub fn steer_direction(left: bool, right: bool) -> f64 {
    f64::from(i8::from(right) - i8::from(left))
}

/// Power change in watts from the keys pressed this frame.
pub fn power_delta(up: bool, down: bool) -> f64 {
    10.0 * f64::from(i8::from(up) - i8::from(down))
}

/// Analog trigger / stick values above this count as pressed.
pub const PAD_PRESS: f32 = 0.35;

/// "Faster" and "stop" from one gamepad: D-pad up / down, left stick up /
/// down, right / left trigger. Triggers and stick are read as analog values
/// (many pads report the triggers as axes, so their button state alone is
/// not reliable).
pub fn pad_throttle(
    stick_y: f32,
    dpad_up: bool,
    dpad_down: bool,
    rt: f32,
    lt: f32,
) -> (bool, bool) {
    let up = dpad_up || stick_y > PAD_PRESS + 0.15 || rt > PAD_PRESS;
    let down = dpad_down || stick_y < -(PAD_PRESS + 0.15) || lt > PAD_PRESS;
    (up && !down, down)
}

/// How far an analog trigger is pulled beyond its resting value. Pads and
/// drivers differ in what a released trigger reads (0, 0.5, −1 …); the
/// lowest value seen is taken as rest, so a released trigger never counts as
/// pressed. Regression: a pad whose released left trigger read ~0.5 kept the
/// brake on (power 0) from the start, so the trainer's power had no effect.
pub fn trigger_pull(value: f32, rest: &mut Option<f32>) -> f32 {
    let r = rest.map_or(value, |r| r.min(value));
    *rest = Some(r);
    value - r
}

/// The power keys of one frame (keyboard and gamepad together).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ThrottleKeys {
    /// ↑ went down this frame (a step).
    pub up_pressed: bool,
    /// ↑ is down (a ramp).
    pub up_held: bool,
    /// ↓ went down this frame (a step down).
    pub down_pressed: bool,
    /// ↓ is down (a ramp down, to 0 W).
    pub down_held: bool,
    /// +10 W / −10 W: no key changes the power by 10 W since v5.18 (Page
    /// Up / Page Down were, spec 3.2.5); the touch − button did until
    /// the screen zones replaced it ([`Self::slower_pressed`]).
    pub plus_10: bool,
    pub minus_10: bool,
    /// A tap on the screen's bottom zone (spec 3.2.3 *Faster / slower
    /// zones*): [`SLOWER_STEP_W`] less keyboard power, down to 0 W.
    pub slower_pressed: bool,
    /// A finger held on the bottom zone: the keyboard power ramps down
    /// (to 0 W; spec 3.2 *Soft lock at 0 W*).
    pub slower_held: bool,
    /// A finger began to hold the bottom zone this frame: no step, but a
    /// new press for the soft lock at 0 W (held at 0 W it brakes, at a
    /// standstill it reverses – as a new ↓ press).
    pub slower_hold_start: bool,
}

impl ThrottleKeys {
    /// Both inputs together (the keys and the touch zones).
    pub fn or(self, o: Self) -> Self {
        Self {
            up_pressed: self.up_pressed || o.up_pressed,
            up_held: self.up_held || o.up_held,
            down_pressed: self.down_pressed || o.down_pressed,
            down_held: self.down_held || o.down_held,
            plus_10: self.plus_10 || o.plus_10,
            minus_10: self.minus_10 || o.minus_10,
            slower_pressed: self.slower_pressed || o.slower_pressed,
            slower_held: self.slower_held || o.slower_held,
            slower_hold_start: self.slower_hold_start || o.slower_hold_start,
        }
    }
}

/// Below this speed (m/s) the rider counts as standing still for the soft
/// lock at 0 W (spec 3.2 *Soft lock at 0 W*): 0.5 km/h. A new press of ↓
/// there reverses; braking stops here and holds.
pub const STANDSTILL_MPS: f64 = 0.5 / 3.6;

/// The HUD's hint at the soft lock: ↓ held to 0 W.
pub const HINT_BRAKE: &str = "release and press again to brake";
/// The HUD's hint when the brake has stopped the rider and ↓ is still
/// held.
pub const HINT_REVERSE: &str = "release and press again to reverse";
/// The HUD's hint while ↑ is held or pressed at [`MAX_KEY_POWER_W`]: it
/// does nothing more.
pub const HINT_MAX: &str = "1000 W is the most the keys add";
/// The HUD's hint when ↑ adds watts on a climb so steep that they hardly
/// move the rider ([`ClientCore::steep_note`]).
pub const HINT_STEEP: &str = "very steep: these watts are only walking pace here";
/// How long a line that says why a press did nothing stays (s): a tap is
/// one frame.
pub const NOTE_S: f64 = 2.5;

/// Where the power keys stand on the way down (spec 3.2 *Soft lock at
/// 0 W*, decided 2026-12-21): ↓ ends at 0 W however long it is held, a new
/// press brakes, a new press at a standstill reverses – never in reverse
/// by accident when the rider only wants to stop.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum KeyPhase {
    /// Riding with the keys: ↓ takes power off down to 0 W.
    #[default]
    Ride,
    /// ↓ held reached 0 W: it stays there (the soft lock; [`HINT_BRAKE`]).
    Locked,
    /// At 0 W with ↓ released: the next press brakes (moving) or reverses
    /// (standing still, below [`STANDSTILL_MPS`]).
    Zero,
    /// ↓ pressed again at 0 W while moving and held: the brake.
    Brake,
    /// The brake stopped the rider and ↓ is still held: standing, never
    /// reversing ([`HINT_REVERSE`]).
    Standing,
    /// ↓ pressed again at a standstill: the power goes below 0 W in steps
    /// and the rider backs at walking pace; ↑ rides forward at once.
    Reverse,
}

impl KeyPhase {
    /// The HUD's hint in this phase, if any.
    pub fn hint(self) -> Option<&'static str> {
        match self {
            KeyPhase::Locked => Some(HINT_BRAKE),
            KeyPhase::Standing => Some(HINT_REVERSE),
            _ => None,
        }
    }
}

/// Keyboard power (↑ / ↓; the touch zones' steps; the gamepad's triggers),
/// up to [`MAX_KEY_POWER_W`], always **added** to the device's power: a
/// trainer's or power meter's (100 W pedalled + 100 W of keys = 200 W in
/// the physics; the trainer's SIM / ERG control never sees the keys), or
/// alone without one. ↑ adds [`POWER_STEP_W`] per press and ramps while
/// held; ↓ takes the same steps and ramp off (spec 3.2 *Power source and
/// the power keys*). With no keyboard power left, ↓ lowers the virtual
/// trainer's power first (e.g. the show mode's 500 W;
/// [`ClientCore::lower_virtual_power`]) to 0 W.
///
/// **The soft lock at 0 W** (spec 3.2 *Soft lock at 0 W*, 2026-12-21; the
/// phases are [`KeyPhase`]): held, ↓ stops at 0 W of keys (and 0 W of the
/// virtual trainer) however long it is held; released and pressed again
/// while moving it brakes ([`ClientCore::set_brake`]; the brake starts
/// gently and gets harder while held, `ocw_sim::physics::brake_deceleration`);
/// the brake stops the rider below [`STANDSTILL_MPS`] and holds while ↓ is
/// held; released and pressed again at a standstill the keys' part goes
/// below 0 W in steps to a total of `ocw_sim::physics::MIN_POWER_W`
/// (−100 W: walking pace backwards at most, spec 3.2 *Negative watts
/// reverse*); ↑ from the reverse rides forward at once. A real trainer's
/// power is never changed: only the keys' part. The same rules for the
/// keyboard, the gamepad, the touch zones, in the desktop, the browser and
/// VR (all feed [`ThrottleKeys`] into this).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct KeyThrottle {
    pub watts: f64,
    pub last_sent_s: f64,
    /// The client's [`ClientCore::key_power_epoch`] last seen.
    pub epoch: u32,
    /// Where the soft lock stands.
    pub phase: KeyPhase,
    /// Why the last ↑ did nothing more, shown until this time (s).
    pub note: Option<(&'static str, f64)>,
}

impl KeyThrottle {
    /// Applies one frame's keys (`dt` s long, at game time `now`) to the
    /// client. Returns the messages for the server and the virtual
    /// trainer's new power when ↓ lowered it (the app sets it).
    pub fn update(
        &mut self,
        client: &mut ClientCore,
        keys: ThrottleKeys,
        dt: f64,
        now: f64,
    ) -> (Vec<Vec<u8>>, Option<f64>) {
        let speed = client.state().speed;
        self.update_at(client, keys, dt, now, speed)
    }

    /// [`Self::update`] with the rider's speed given (m/s; the predicted
    /// one in a ride): the pure state machine's tests set it.
    pub fn update_at(
        &mut self,
        client: &mut ClientCore,
        keys: ThrottleKeys,
        dt: f64,
        now: f64,
        speed: f64,
    ) -> (Vec<Vec<u8>>, Option<f64>) {
        let mut out = Vec::new();
        if self.epoch != client.key_power_epoch() {
            self.epoch = client.key_power_epoch();
            self.watts = client.key_power_w();
            // A power set from outside (`sim.power`, a ride's reset) starts
            // over: the lock or brake of an earlier way down is gone, or ↓
            // would brake at a virtual trainer's new power instead of
            // lowering it.
            self.phase = KeyPhase::Ride;
        }
        // The keys' part set from outside (the console's `sim.power`).
        if self.watts < 0.0 {
            self.phase = KeyPhase::Reverse;
        } else if self.phase == KeyPhase::Reverse {
            self.phase = KeyPhase::Zero;
        }
        let press = keys.down_pressed || keys.slower_pressed || keys.slower_hold_start;
        let held = keys.down_held || keys.slower_held;
        let up = keys.up_pressed || keys.up_held || keys.plus_10;
        let mut virtual_w = None;
        let mut wanted = self.watts;
        if up {
            // ↑ ends any brake and rides forward; from the reverse at once
            // (no lock on the way up).
            if self.phase == KeyPhase::Reverse && keys.up_pressed {
                wanted = 0.0;
            }
            self.phase = KeyPhase::Ride;
            wanted =
                ramp(wanted, keys.up_pressed, keys.up_held, dt) + power_delta(keys.plus_10, false);
        } else {
            let step_down = if keys.down_pressed { POWER_STEP_W } else { 0.0 }
                + if keys.slower_pressed {
                    SLOWER_STEP_W
                } else {
                    0.0
                }
                + if keys.minus_10 { 10.0 } else { 0.0 };
            let ramp_down = if held { POWER_RAMP_W_PER_S * dt } else { 0.0 };
            match self.phase {
                KeyPhase::Ride => {
                    let at_zero = self.watts <= 0.0 && !self.virtual_left(client);
                    if at_zero && press {
                        // The first press at 0 W: the lock, nothing more.
                        self.phase = if held {
                            KeyPhase::Locked
                        } else {
                            KeyPhase::Zero
                        };
                    } else if step_down + ramp_down > 0.0 {
                        let before = self.watts;
                        let mut w = before - step_down - ramp_down;
                        // A press that crosses 0 W of keys stops there (the
                        // virtual trainer's own power, exactly); the next
                        // one goes on into it; a hold goes on through.
                        if step_down > 0.0 && before > 0.0 && w < 0.0 {
                            w = 0.0;
                        }
                        let below = before.min(0.0) - w;
                        if below > 0.0
                            && let Some((v, sample)) = client.lower_virtual_power(below)
                        {
                            out.push(sample);
                            virtual_w = Some(v);
                        }
                        // Never below 0 W of keys on the way down.
                        wanted = w.max(0.0);
                        let reached = wanted <= 0.0 && !self.virtual_left(client);
                        if reached {
                            self.phase = if held {
                                KeyPhase::Locked
                            } else {
                                KeyPhase::Zero
                            };
                        }
                    }
                }
                KeyPhase::Locked => {
                    if !held {
                        self.phase = KeyPhase::Zero;
                    }
                }
                KeyPhase::Zero => {
                    if press {
                        if speed >= STANDSTILL_MPS {
                            self.phase = KeyPhase::Brake;
                            out.extend(client.set_brake(true));
                        } else {
                            self.phase = KeyPhase::Reverse;
                            // A press's step below 0 W (a hold on the
                            // touch zone, which takes none: a tap's).
                            wanted = -step_down.max(SLOWER_STEP_W);
                        }
                    }
                }
                KeyPhase::Brake | KeyPhase::Standing => {
                    if !held {
                        self.phase = KeyPhase::Zero;
                    } else if speed < STANDSTILL_MPS {
                        self.phase = KeyPhase::Standing;
                    }
                }
                KeyPhase::Reverse => {
                    wanted = self.watts - step_down - ramp_down;
                }
            }
        }
        let braking = matches!(self.phase, KeyPhase::Brake | KeyPhase::Standing);
        // With a trainer the brake holds while ↓ is, whatever the legs do.
        client.hold_brake(braking);
        if !braking && client.braking() {
            out.extend(client.set_brake(false));
        }
        self.watts = wanted.clamp(client.key_power_floor_w(), MAX_KEY_POWER_W);
        if up {
            let capped = self.watts >= MAX_KEY_POWER_W;
            let why = client
                .power_held_note()
                .or(capped.then_some(HINT_MAX))
                .or_else(|| client.steep_note(self.watts));
            self.note = why.map(|w| (w, now + NOTE_S));
        } else if press || self.note.is_some_and(|(_, until)| now >= until) {
            self.note = None;
        }
        client.set_key_hint(self.phase.hint().or(self.note.map(|(w, _)| w)));
        // Send the rider's new power at most every KEY_SEND_INTERVAL_S
        // while it ramps, and at once for a step (a press) or when it
        // reached 0 or the floor.
        let changed = (self.watts - client.key_power_w()).abs() > 1e-9;
        let edge = self.watts == 0.0 || self.watts == client.key_power_floor_w();
        let step = keys.up_pressed || press;
        if changed && (now - self.last_sent_s >= KEY_SEND_INTERVAL_S || edge || step) {
            self.last_sent_s = now;
            out.extend(client.set_key_power(self.watts));
        }
        (out, virtual_w)
    }

    /// [`Self::update`] in unicorn flight (spec 3.2 *The rider's watts in
    /// flight*): the same steps, ramp and cap, on the rider who stands
    /// below. Down ends at 0 W: a standing rider needs no brake, and a
    /// reverse set in the air would back him off the road after landing.
    pub fn update_in_flight(
        &mut self,
        client: &mut ClientCore,
        mut keys: ThrottleKeys,
        dt: f64,
        now: f64,
    ) -> (Vec<Vec<u8>>, Option<f64>) {
        if self.watts <= 0.0 && !self.virtual_left(client) {
            keys = ThrottleKeys {
                down_pressed: false,
                down_held: false,
                slower_pressed: false,
                slower_held: false,
                slower_hold_start: false,
                minus_10: false,
                ..keys
            };
        }
        let out = self.update_at(client, keys, dt, now, 0.0);
        if matches!(self.phase, KeyPhase::Locked | KeyPhase::Zero) {
            // The way down starts over after the landing: the first ↓
            // there is the lock, not the brake or the reverse.
            self.phase = KeyPhase::Ride;
            client.set_key_hint(self.note.map(|(w, _)| w));
        }
        out
    }

    /// Whether the virtual trainer still gives power ↓ can take off.
    fn virtual_left(&self, client: &ClientCore) -> bool {
        client.virtual_device() && !client.measured_power() && client.device_power_w() > 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_devices::DeviceEvent;

    #[test]
    fn a_released_trigger_never_counts_as_pressed() {
        // Regression: a pad whose released trigger reads 0.5 (centred axis
        // mapping) kept "stop" pressed and the brake on.
        let mut rest = None;
        assert_eq!(trigger_pull(0.5, &mut rest), 0.0);
        assert_eq!(
            pad_throttle(0.0, false, false, 0.0, trigger_pull(0.5, &mut rest)),
            (false, false)
        );
        // Pulled fully: pressed.
        assert!(trigger_pull(1.0, &mut rest) > PAD_PRESS);
        // A pad reading −1 at rest, +1 pulled.
        let mut rest = None;
        assert_eq!(trigger_pull(-1.0, &mut rest), 0.0);
        assert!(trigger_pull(1.0, &mut rest) > PAD_PRESS);
        // A normal pad (0 at rest): half pulled counts.
        let mut rest = None;
        trigger_pull(0.0, &mut rest);
        assert!(trigger_pull(0.5, &mut rest) > PAD_PRESS);
        // Pulled at the first reading: counts once the trigger was released.
        let mut rest = None;
        assert_eq!(trigger_pull(1.0, &mut rest), 0.0);
        trigger_pull(0.0, &mut rest);
        assert!(trigger_pull(1.0, &mut rest) > PAD_PRESS);
    }

    #[test]
    fn gamepad_faster_and_stop_from_dpad_stick_and_triggers() {
        // Nothing pressed, small stick and trigger noise: nothing.
        assert_eq!(pad_throttle(0.2, false, false, 0.1, 0.1), (false, false));
        // Faster: D-pad up, stick up, right trigger half pressed.
        assert_eq!(pad_throttle(0.0, true, false, 0.0, 0.0), (true, false));
        assert_eq!(pad_throttle(0.9, false, false, 0.0, 0.0), (true, false));
        assert_eq!(pad_throttle(0.0, false, false, 0.5, 0.0), (true, false));
        // Stop: D-pad down, stick down, left trigger; stop wins over faster.
        assert_eq!(pad_throttle(0.0, false, true, 0.0, 0.0), (false, true));
        assert_eq!(pad_throttle(-0.9, false, false, 0.0, 0.0), (false, true));
        assert_eq!(pad_throttle(0.0, false, false, 0.0, 0.6), (false, true));
        assert_eq!(pad_throttle(0.0, true, false, 0.0, 0.9), (false, true));
    }

    #[test]
    fn junction_keys_choose_the_exit_and_never_take_the_arrows() {
        use JunctionKey::*;
        assert_eq!(junction_key(true, false), Select(-1));
        assert_eq!(junction_key(false, true), Select(1));
        assert_eq!(junction_key(true, true), None, "both: no change");
        assert_eq!(junction_key(false, false), None);
    }

    #[test]
    fn key_mapping() {
        assert_eq!(steer_direction(true, false), -1.0);
        assert_eq!(steer_direction(false, true), 1.0);
        assert_eq!(steer_direction(true, true), 0.0);
        assert_eq!(steer_direction(false, false), 0.0);
    }

    #[test]
    fn stick_leans_proportionally_with_a_dead_zone() {
        assert_eq!(stick_lean(0.05), 0.0);
        assert_eq!(stick_lean(-0.05), 0.0);
        assert!((stick_lean(0.5) - 0.5 * ocw_sim::physics::MAX_STEER_LEAN).abs() < 1e-6);
        assert_eq!(stick_lean(-3.0), -ocw_sim::physics::MAX_STEER_LEAN);
    }

    #[test]
    fn lean_keys_ramp_hold_and_pause_at_upright() {
        let frame = 1.0 / 60.0;
        let mut pause = 0.0;
        // Hold right for half a second: leaning right.
        let mut lean = 0.0;
        for _ in 0..30 {
            lean = lean_ramp(lean, 1.0, &mut pause, frame);
        }
        assert!((lean - 0.2).abs() < 1e-9, "{lean}");
        // Released: the lean stays.
        assert_eq!(lean_ramp(lean, 0.0, &mut pause, 1.0), lean);
        // Left straightens up (0.5 s) and pauses at upright while held.
        for _ in 0..(30 + 17) {
            lean = lean_ramp(lean, -1.0, &mut pause, frame);
        }
        assert_eq!(lean, 0.0);
        // Released and pressed again: it leans left at once.
        lean = lean_ramp(lean, 0.0, &mut pause, frame);
        lean = lean_ramp(lean, -1.0, &mut pause, 0.5);
        assert!(lean < 0.0);
        // Never beyond the limit.
        lean = lean_ramp(lean, -1.0, &mut pause, 100.0);
        assert_eq!(lean, -ocw_sim::physics::MAX_STEER_LEAN);
        assert_eq!(power_delta(true, false), 10.0);
        assert_eq!(power_delta(false, true), -10.0);
        assert_eq!(power_delta(true, true), 0.0);
    }

    /// Regression: holding the opposite key used to stop the lean at
    /// upright until the key was released, so a rider leaning into the
    /// road edge could not steer back out by holding it.
    #[test]
    fn held_opposite_key_leans_on_to_the_other_side() {
        let frame = 1.0 / 60.0;
        let mut pause = 0.0;
        let mut lean = ocw_sim::physics::MAX_STEER_LEAN;
        let mut upright_s = 0.0;
        // Hold left for 3 s: through upright, a short pause, then left.
        for _ in 0..180 {
            lean = lean_ramp(lean, -1.0, &mut pause, frame);
            if lean == 0.0 {
                upright_s += frame;
            }
        }
        assert!(
            (upright_s - LEAN_UPRIGHT_PAUSE_S).abs() < 2.5 * frame,
            "{upright_s}"
        );
        assert!(lean < -0.3, "{lean}");
    }

    #[test]
    fn up_ramps_the_power_and_stops_at_the_cap() {
        assert_eq!(ramp(200.0, false, false, 1.0), 200.0);
        // A short tap (one frame at 144 FPS) adds a full step.
        let tap = ramp(200.0, true, true, 1.0 / 144.0);
        assert!((tap - 226.7).abs() < 0.1, "{tap}");
        // Holding: +250 W/s.
        assert_eq!(ramp(200.0, false, true, 0.4), 300.0);
        assert_eq!(ramp(990.0, true, true, 1.0), MAX_KEY_POWER_W);
        // Above the cap (set via the console) the key does not lower it.
        assert_eq!(ramp(1500.0, false, true, 1.0), 1500.0);
    }

    fn client() -> ClientCore {
        ClientCore::new(
            ocw_world::Route::test_loop(),
            "K",
            ocw_core::RiderProfile::default(),
        )
    }

    const UP: ThrottleKeys = ThrottleKeys {
        up_pressed: true,
        up_held: true,
        down_pressed: false,
        down_held: false,
        plus_10: false,
        minus_10: false,
        slower_pressed: false,
        slower_held: false,
        slower_hold_start: false,
    };
    const DOWN: ThrottleKeys = ThrottleKeys {
        up_pressed: false,
        up_held: false,
        down_pressed: true,
        down_held: true,
        plus_10: false,
        minus_10: false,
        slower_pressed: false,
        slower_held: false,
        slower_hold_start: false,
    };

    const NONE: ThrottleKeys = ThrottleKeys {
        up_pressed: false,
        up_held: false,
        down_pressed: false,
        down_held: false,
        plus_10: false,
        minus_10: false,
        slower_pressed: false,
        slower_held: false,
        slower_hold_start: false,
    };
    const HELD: ThrottleKeys = ThrottleKeys {
        down_held: true,
        ..NONE
    };

    /// Regression: after ↓ had taken the power to 0 W, `sim.power` gave
    /// the virtual trainer power again – and the next ↓ braked at 200 W
    /// instead of lowering it (the browser's touch check, 2026-12-24).
    #[test]
    fn down_lowers_a_virtual_power_set_again_after_the_soft_lock() {
        let mut client = client();
        let mut t = KeyThrottle::default();
        client.set_virtual_device(true);
        client.set_key_power(POWER_STEP_W);
        t.watts = POWER_STEP_W;
        // Down to 0 W and let go: the lock is armed.
        t.update_at(&mut client, DOWN, 0.02, 1.0, 5.0);
        t.update_at(&mut client, NONE, 0.02, 1.02, 5.0);
        assert_eq!(t.phase, KeyPhase::Zero);
        // `sim.power 200`: the console overrides the keys' part and the
        // virtual trainer sends its new power.
        client.override_key_power(0.0);
        client.on_device_event(DeviceEvent::Power {
            watts: 200.0,
            cadence_rpm: None,
            timestamp: Default::default(),
        });
        let tap = ThrottleKeys {
            down_pressed: true,
            ..NONE
        };
        let (_, virtual_w) = t.update_at(&mut client, tap, 0.02, 2.0, 5.0);
        assert_eq!(virtual_w, Some(200.0 - POWER_STEP_W));
        assert!(!client.braking());
        assert_eq!(t.phase, KeyPhase::Ride);
    }

    #[test]
    fn throttle_keys_add_power_and_down_steps_down_to_zero() {
        let mut client = client();
        let mut t = KeyThrottle::default();
        // A tap: a step, sent at once.
        let (msgs, virtual_w) = t.update_at(&mut client, UP, 0.0, 1.0, 5.0);
        assert_eq!(virtual_w, None);
        assert_eq!(msgs.len(), 1);
        assert_eq!(client.key_power_w(), POWER_STEP_W);
        // Held: ramps, but sends at most every KEY_SEND_INTERVAL_S.
        let held = ThrottleKeys {
            up_held: true,
            ..NONE
        };
        let (msgs, _) = t.update_at(&mut client, held, 0.02, 1.02, 5.0);
        assert!(msgs.is_empty());
        assert!(t.watts > POWER_STEP_W);
        let (msgs, _) = t.update_at(&mut client, held, 0.1, 1.2, 5.0);
        assert_eq!(msgs.len(), 1);
        // ↓: the same step off, no brake.
        t.watts = 100.0;
        client.set_key_power(100.0);
        t.update_at(&mut client, DOWN, 0.0, 2.0, 5.0);
        t.update_at(&mut client, NONE, 0.02, 2.02, 5.0);
        assert_eq!(client.key_power_w(), 100.0 - POWER_STEP_W);
        assert!(!client.braking());
        // Held: 250 W/s off …
        t.update_at(&mut client, HELD, 0.2, 3.0, 5.0);
        assert_eq!(client.key_power_w(), 100.0 - POWER_STEP_W - 50.0);
        // … down to 0 W and no lower however long (the soft lock).
        for i in 0..100 {
            t.update_at(&mut client, HELD, 0.1, 4.0 + f64::from(i) * 0.1, 5.0);
            assert!(client.key_power_w() >= 0.0);
            assert!(!client.braking());
        }
        assert_eq!(client.key_power_w(), 0.0);
        assert_eq!(t.phase, KeyPhase::Locked);
        // The touch +10 W adds 10 W.
        let page = ThrottleKeys {
            plus_10: true,
            ..NONE
        };
        t.update_at(&mut client, page, 0.01, 20.0, 5.0);
        assert_eq!(client.key_power_w(), 10.0);
        assert_eq!(t.phase, KeyPhase::Ride);
    }

    /// Spec 3.2 *Soft lock at 0 W* (decided 2026-12-21), row by row: ↓
    /// held from 150 W ends at 0 W and stays (the hint says how to
    /// brake); released and pressed again while moving it brakes, held
    /// to a stop it stays standing (the hint says how to reverse) –
    /// never reversing; released and pressed again at a standstill
    /// (below 0.5 km/h) the power goes below 0 W in steps to −100 W
    /// (walking pace at most); ↑ rides forward at once.
    #[test]
    fn the_soft_lock_at_zero_watts_row_by_row() {
        use ocw_sim::physics::MIN_POWER_W;
        let mut client = client();
        let mut t = KeyThrottle::default();
        client.set_key_power(150.0);
        t.watts = 150.0;
        let mut now = 0.0;
        let mut frame = |t: &mut KeyThrottle, c: &mut ClientCore, k: ThrottleKeys, v: f64| {
            now += 0.02;
            t.update_at(c, k, 0.02, now, v);
        };
        // Row 1: riding, ↓ held: steps down to 0 W and stops there.
        frame(&mut t, &mut client, DOWN, 8.0);
        for _ in 0..500 {
            frame(&mut t, &mut client, HELD, 8.0);
            assert!(client.key_power_w() >= 0.0, "never below 0 W");
            assert!(!client.braking(), "never the brake");
        }
        assert_eq!(client.key_power_w(), 0.0);
        assert_eq!(t.phase, KeyPhase::Locked);
        assert_eq!(client.key_hint(), Some(HINT_BRAKE));
        assert!(client.power_status(false).contains(HINT_BRAKE));
        // Released: armed, no hint.
        frame(&mut t, &mut client, NONE, 7.5);
        assert_eq!(t.phase, KeyPhase::Zero);
        assert_eq!(client.key_hint(), None);
        // Row 2: pressed again while moving: the brake, held.
        frame(&mut t, &mut client, DOWN, 7.0);
        assert!(client.braking(), "the brake");
        assert_eq!(t.phase, KeyPhase::Brake);
        assert_eq!(client.key_power_w(), 0.0);
        frame(&mut t, &mut client, HELD, 3.0);
        assert!(client.braking());
        // Just above the threshold it still brakes.
        frame(&mut t, &mut client, HELD, STANDSTILL_MPS + 0.01);
        assert_eq!(t.phase, KeyPhase::Brake);
        // Row 3: stopped (below 0.5 km/h) with ↓ still held: standing,
        // the brake holds, no reverse.
        for _ in 0..200 {
            frame(&mut t, &mut client, HELD, 0.0);
            assert_eq!(client.key_power_w(), 0.0, "no reverse while held");
        }
        assert_eq!(t.phase, KeyPhase::Standing);
        assert!(client.braking(), "it holds");
        assert_eq!(client.key_hint(), Some(HINT_REVERSE));
        assert!(client.power_status(false).contains(HINT_REVERSE));
        // Released: the brake ends.
        frame(&mut t, &mut client, NONE, 0.0);
        assert!(!client.braking());
        assert_eq!(t.phase, KeyPhase::Zero);
        // Row 4: pressed again at a standstill: the reverse, in steps.
        frame(&mut t, &mut client, DOWN, 0.1);
        assert_eq!(t.phase, KeyPhase::Reverse);
        assert_eq!(client.key_power_w(), -POWER_STEP_W);
        assert!(!client.braking());
        frame(&mut t, &mut client, NONE, -0.2);
        let tap = ThrottleKeys {
            down_pressed: true,
            ..NONE
        };
        frame(&mut t, &mut client, tap, -0.3);
        frame(&mut t, &mut client, NONE, -0.4);
        assert_eq!(client.key_power_w(), -2.0 * POWER_STEP_W);
        // Held: on to −100 W (walking pace, 5 km/h) and no lower.
        for _ in 0..100 {
            frame(&mut t, &mut client, HELD, -1.0);
        }
        assert_eq!(client.key_power_w(), MIN_POWER_W);
        assert!(client.reversing());
        // Row 5: ↑ from the reverse rides forward at once, no lock.
        frame(&mut t, &mut client, UP, -1.3);
        // One step (and one frame of the ramp) above 0 W.
        let w = client.key_power_w();
        assert!(w > 0.0 && w <= POWER_STEP_W + 5.0 + 1e-9, "{w}");
        assert_eq!(t.phase, KeyPhase::Ride);
        assert!(!client.reversing());
    }

    /// The pressed-again rule: a new press at 0 W while still rolling
    /// brakes – but a press that only reaches 0 W never does, and a ↓
    /// held through the stop never reverses; a press at a standstill that
    /// only reaches 0 W locks first (one more press reverses).
    #[test]
    fn held_versus_pressed_again_and_the_threshold() {
        let mut client = client();
        let mut t = KeyThrottle::default();
        client.set_key_power(25.0);
        t.watts = 25.0;
        // A tap from 25 W reaches 0 W: no brake, armed.
        t.update_at(&mut client, DOWN, 0.0, 0.02, 0.0);
        t.update_at(&mut client, NONE, 0.0, 0.04, 0.0);
        assert_eq!((client.key_power_w(), client.braking()), (0.0, false));
        assert_eq!(t.phase, KeyPhase::Zero);
        // Standing (0.49 km/h): the next press reverses.
        t.update_at(&mut client, DOWN, 0.0, 0.06, 0.49 / 3.6);
        assert_eq!(t.phase, KeyPhase::Reverse);
        assert!(client.key_power_w() < 0.0);
        // ↑ forward, then ↓ to 0 W again, released.
        t.update_at(&mut client, UP, 0.0, 0.08, 0.0);
        t.update_at(&mut client, NONE, 0.0, 0.10, 0.0);
        t.update_at(&mut client, DOWN, 0.0, 0.12, 0.0);
        t.update_at(&mut client, NONE, 0.0, 0.14, 0.0);
        assert_eq!(t.phase, KeyPhase::Zero);
        // Rolling at 0.51 km/h: the next press brakes.
        t.update_at(&mut client, DOWN, 0.0, 0.16, 0.51 / 3.6);
        assert_eq!(t.phase, KeyPhase::Brake);
        assert!(client.braking());
        // Released before the stop: rolls on, armed again.
        t.update_at(&mut client, NONE, 0.0, 0.18, 0.4);
        assert!(!client.braking());
        assert_eq!(t.phase, KeyPhase::Zero);
        // ↑ during the brake ends it at once.
        t.update_at(&mut client, DOWN, 0.0, 0.20, 3.0);
        assert!(client.braking());
        t.update_at(&mut client, UP, 0.0, 0.22, 3.0);
        assert!(!client.braking());
        assert_eq!(client.key_power_w(), POWER_STEP_W);
        // At 0 W from the start (no power yet): the first press only
        // locks, it never brakes.
        let mut client = self::client();
        let mut t = KeyThrottle::default();
        t.update_at(&mut client, DOWN, 0.0, 1.0, 6.0);
        assert_eq!(t.phase, KeyPhase::Locked);
        assert!(!client.braking());
    }

    #[test]
    fn up_stops_at_the_1000_w_cap() {
        let mut client = client();
        let mut t = KeyThrottle::default();
        for i in 0..60 {
            t.update(&mut client, UP, 0.0, f64::from(i));
        }
        assert_eq!(client.key_power_w(), MAX_KEY_POWER_W);
        let (msgs, _) = t.update(&mut client, UP, 0.5, 100.0);
        assert!(msgs.is_empty(), "Up does nothing more");
        assert_eq!(client.key_power_w(), MAX_KEY_POWER_W);
    }

    /// The screen's bottom zone (spec 3.2.3): a tap takes 10 W of the
    /// keyboard power down to 0 W; held it ramps down to 0 W and stops
    /// there (the soft lock); a hold started at 0 W while rolling brakes
    /// while held, a tap at a standstill reverses in 10 W steps.
    #[test]
    fn slower_steps_down_to_zero_and_a_new_hold_brakes() {
        let mut client = client();
        let mut t = KeyThrottle::default();
        client.set_key_power(25.0);
        t.watts = 25.0;
        let slower = ThrottleKeys {
            slower_pressed: true,
            ..NONE
        };
        // The press that would cross 0 W stops there.
        for (i, want) in [15.0, 5.0, 0.0].into_iter().enumerate() {
            t.update_at(&mut client, slower, 0.01, 1.0 + i as f64, 6.0);
            assert!(!client.braking());
            assert_eq!(t.watts, want);
        }
        // The next tap at 0 W while rolling: a new press – the brake for
        // as long as it lasts (a tap: one frame).
        t.update_at(&mut client, slower, 0.01, 4.0, 6.0);
        assert!(client.braking());
        assert_eq!(t.watts, 0.0);
        t.update_at(&mut client, NONE, 0.01, 4.1, 6.0);
        assert!(!client.braking());
        t.watts = 300.0;
        client.set_key_power(300.0);
        t.phase = KeyPhase::Ride;
        let held = ThrottleKeys {
            slower_held: true,
            ..NONE
        };
        t.update_at(&mut client, held, 0.4, 8.0, 6.0);
        assert_eq!(t.watts, 200.0);
        t.update_at(&mut client, held, 2.0, 9.0, 6.0);
        assert!(!client.braking());
        assert_eq!(t.watts, 0.0);
        assert_eq!(t.phase, KeyPhase::Locked);
        t.update_at(&mut client, NONE, 0.02, 9.1, 6.0);
        // A new hold (no step) while rolling: the brake while held.
        let start = ThrottleKeys {
            slower_held: true,
            slower_hold_start: true,
            ..NONE
        };
        t.update_at(&mut client, start, 0.02, 9.2, 6.0);
        assert!(client.braking());
        t.update_at(&mut client, held, 0.02, 9.3, 0.0);
        assert_eq!(t.phase, KeyPhase::Standing);
        t.update_at(&mut client, NONE, 0.02, 9.4, 0.0);
        assert!(!client.braking());
        // A tap at a standstill: the reverse, 10 W.
        t.update_at(&mut client, slower, 0.02, 9.5, 0.0);
        assert_eq!(client.key_power_w(), -SLOWER_STEP_W);
    }
}
