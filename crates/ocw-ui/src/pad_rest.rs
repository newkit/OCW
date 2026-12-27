//! Gamepad controls that rest pushed (spec 3.2 *The power keys: seen,
//! logged and in flight*, *A resting control counts nothing*).
//!
//! A wireless keyboard's or mouse's receiver may offer a gamepad that is
//! not there, and pads differ in what a released trigger reads: a stick at
//! −1 or a trigger at 0.5 from the first event on then held "stop" (every ↑
//! was taken back), "faster" (the watts climbed by themselves) or, in
//! unicorn flight, the speed and the view's pitch. A `Gamepad` reads 0 on
//! everything before its first event, so nothing that reads it can tell:
//! [`rest_pads`] looks at the raw events, once for all readers (ride,
//! flight, camera, globe).
//!
//! What a control reads **first** says little by itself – a digital stick
//! or trigger goes from 0 to its end in one event, and that push must
//! count. So a stick, trigger or D-pad direction whose first reading is
//! pushed *rests* there only if
//! - it came within [`CONNECT_S`] of the pad's connection (the state the
//!   pad was found in), or
//! - controls of two parts of the pad (both sticks, a stick and a trigger,
//!   …) read pushed for the first time in the same frame, or
//! - it has not moved at all for [`UNCHANGED_S`] since: until then it
//!   counts.
//!
//! A resting stick axis counts nothing until it comes back to the centre,
//! a resting trigger or direction only what it is pushed beyond its rest.
//! The other buttons are left alone: the first thing a pad sends is often a
//! real press of one.

use std::collections::HashMap;

use bevy::input::gamepad::{GamepadInput, RawGamepadEvent};
use bevy::prelude::*;

/// A first reading at least this far out is pushed.
const PUSHED: f32 = 0.25;
/// Readings closer than this are the same.
const SAME: f32 = 0.02;
/// Readings this soon after the connection (s) are the pad as it was found.
pub const CONNECT_S: f64 = 1.0;
/// A first push that has not moved for this long (s) is a rest.
pub const UNCHANGED_S: f64 = 8.0;
/// A button's rest below this is an ordinary released button.
const RELEASED: f32 = 0.1;

/// What is known of one control since its pad connected.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Control {
    /// Seen released or moving: it counts.
    Used,
    /// Pushed to this value at its first reading, at this time, and still
    /// there: it counts for now.
    First(f32, f64),
    /// Rests at this value.
    Rests(f32),
}

/// The part of the pad a control that may rest pushed belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    LeftStick,
    RightStick,
    LeftTrigger,
    RightTrigger,
    DPad,
}

fn part(c: GamepadInput) -> Option<Part> {
    use GamepadAxis as A;
    use GamepadButton as B;
    Some(match c {
        GamepadInput::Axis(A::LeftStickX | A::LeftStickY) => Part::LeftStick,
        GamepadInput::Axis(A::RightStickX | A::RightStickY) => Part::RightStick,
        GamepadInput::Button(B::LeftTrigger2) => Part::LeftTrigger,
        GamepadInput::Button(B::RightTrigger2) => Part::RightTrigger,
        GamepadInput::Button(B::DPadUp | B::DPadDown | B::DPadLeft | B::DPadRight) => Part::DPad,
        _ => return None,
    })
}

/// Whether the state a pad is found in counts as rest for `p`. A browser
/// shows a pad only once a button is pressed: that press is a real one.
fn found_at_rest(p: Part) -> bool {
    !(cfg!(target_arch = "wasm32") && p == Part::DPad)
}

impl Control {
    /// A new raw reading `v` of a control not seen for the first time.
    fn read(self, c: GamepadInput, v: f32) -> Self {
        match (self, c) {
            (Self::Used, _) => Self::Used,
            (Self::First(at, _), _) if (v - at).abs() < SAME => self,
            (Self::First(..), _) => Self::Used,
            // A stick: back towards the centre, or on its other side.
            (Self::Rests(r), GamepadInput::Axis(_)) => {
                if v * r < 0.0 || v.abs() < 0.5 * r.abs() {
                    Self::Used
                } else {
                    self
                }
            }
            // A trigger or button: the lowest value is its rest.
            (Self::Rests(r), GamepadInput::Button(_)) => match r.min(v) {
                r if r < RELEASED => Self::Used,
                r => Self::Rests(r),
            },
        }
    }

    /// What the raw reading `v` counts, if not itself.
    fn counts(self, c: GamepadInput, v: f32) -> Option<f32> {
        match (self, c) {
            (Self::Rests(_), GamepadInput::Axis(_)) => Some(0.0),
            (Self::Rests(r), GamepadInput::Button(_)) => Some((v - r).max(0.0)),
            _ => None,
        }
    }
}

/// One pad's controls.
#[derive(Debug)]
struct PadRest {
    connected: f64,
    controls: HashMap<GamepadInput, Control>,
}

/// What [`rest_pads`] remembers of every pad.
#[derive(Debug, Default)]
pub struct PadRests(HashMap<Entity, PadRest>);

/// Holds the controls that rest pushed at what they count (see the module),
/// before anything reads the pads.
/// The VR controllers are left out: they have no rest to guess (OpenXR and
/// WebXR read them from their centre).
pub fn rest_pads(
    time: Option<Res<Time>>,
    mut events: MessageReader<RawGamepadEvent>,
    mut pads: Query<
        (Entity, &mut Gamepad, Option<&Name>),
        Without<ocw_render::vr::controllers::VrPad>,
    >,
    mut rests: Local<PadRests>,
) {
    let now = time.map_or(0.0, |t| t.elapsed_secs_f64());
    rests.0.retain(|e, _| pads.contains(*e));
    for (e, _, _) in &pads {
        rests.0.entry(e).or_insert_with(|| PadRest {
            connected: now,
            controls: default(),
        });
    }
    // The last raw reading of every control that had one this frame.
    let mut read: HashMap<(Entity, GamepadInput), f32> = HashMap::new();
    let mut found: Vec<(Entity, GamepadInput, f32)> = Vec::new();
    for ev in events.read() {
        let (e, c, v) = match ev {
            RawGamepadEvent::Axis(a) => (a.gamepad, GamepadInput::Axis(a.axis), a.value),
            RawGamepadEvent::Button(b) => (b.gamepad, GamepadInput::Button(b.button), b.value),
            RawGamepadEvent::Connection(_) => continue,
        };
        let (Some(pad), Some(part)) = (rests.0.get_mut(&e), part(c)) else {
            continue;
        };
        read.insert((e, c), v);
        let next = match pad.controls.get(&c) {
            Some(s) => s.read(c, v),
            None if v.abs() < PUSHED => Control::Used,
            None if now - pad.connected < CONNECT_S && found_at_rest(part) => {
                found.push((e, c, v));
                Control::Rests(v)
            }
            None => Control::First(v, now),
        };
        pad.controls.insert(c, next);
    }
    for (e, pad) in &mut rests.0 {
        // Two parts of the pad pushed for the first time at once.
        let mut firsts = pad.controls.iter().filter_map(|(c, s)| match s {
            Control::First(_, at) if *at == now => part(*c),
            _ => None,
        });
        let one = firsts.next();
        let at_once = firsts.any(|p| Some(p) != one);
        for (c, s) in &mut pad.controls {
            let Control::First(v, at) = *s else {
                continue;
            };
            if (at_once && at == now) || now - at >= UNCHANGED_S {
                *s = Control::Rests(v);
                read.insert((*e, *c), v);
                found.push((*e, *c, v));
            }
        }
    }
    for (e, c, v) in found {
        let name = pads.get(e).ok().and_then(|p| p.2);
        let name = name.map_or("gamepad", |n| n.as_str());
        info!("{name}: {c:?} rests at {v:.2}, ignored until it moves");
    }
    for ((e, c), v) in read {
        let state = rests.0.get(&e).and_then(|p| p.controls.get(&c));
        let Some(counts) = state.and_then(|s| s.counts(c, v)) else {
            continue;
        };
        let Ok((_, mut pad, _)) = pads.get_mut(e) else {
            continue;
        };
        match c {
            GamepadInput::Axis(a) => {
                pad.analog_mut().set(a, counts);
            }
            GamepadInput::Button(b) => {
                pad.analog_mut().set(b, counts);
                // Bevy's press is the raw value's.
                if counts <= ocw_client::input::PAD_PRESS {
                    pad.digital_mut().reset(b);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resting_trigger_counts_what_it_is_pulled_beyond_its_rest() {
        let lt = GamepadInput::Button(GamepadButton::LeftTrigger2);
        let s = Control::Rests(0.5);
        assert_eq!(s.counts(lt, 0.5), Some(0.0));
        assert_eq!(s.read(lt, 1.0).counts(lt, 1.0), Some(0.5));
        assert_eq!(s.read(lt, 0.4), Control::Rests(0.4));
        assert_eq!(s.read(lt, 0.0), Control::Used, "an ordinary trigger");
    }

    #[test]
    fn a_resting_stick_counts_again_from_the_centre_or_the_other_side() {
        let y = GamepadInput::Axis(GamepadAxis::LeftStickY);
        let s = Control::Rests(-1.0);
        assert_eq!(s.read(y, -0.9).counts(y, -0.9), Some(0.0));
        assert_eq!(s.read(y, -0.2), Control::Used);
        assert_eq!(s.read(y, 1.0), Control::Used);
    }
}
