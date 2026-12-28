//! Short one-shot sounds (spec §3.3): menu navigation, the event
//! countdown and finish, workout step changes, a gear-shift click and test
//! tones – all synthesised here (our own work, no samples). The functions
//! that decide *when* a cue plays (from the menu view, the event countdown,
//! the workout) are pure and unit-tested.

use std::f32::consts::PI;

use super::dsp::{Noise, Svf};
use super::mix::Bus;

/// A one-shot sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cue {
    /// Menu focus moved.
    UiMove,
    /// A value changed (← / → on a row).
    UiValue,
    /// A page opened (or the menu).
    UiConfirm,
    /// One page back (or the menu closed).
    UiBack,
    /// Countdown "3", "2", "1".
    CountdownBeep,
    /// Countdown "GO!".
    CountdownGo,
    /// Crossed the finish (race, time trial): a rising chime.
    Finish,
    /// A workout step began.
    WorkoutStep,
    /// A gear change: a mechanical double click.
    GearShift,
    /// God mode (spec §14 Phase 13C): the transformation's chime, into the
    /// unicorn and back.
    GodChime,
    /// A soft wing beat (a downstroke of the unicorn's wings).
    WingBeat,
    /// A muffled hoof beat on air (the unicorn's gallop while slow).
    Hoof,
    /// A soft bump (spec §14 Phase 12C): a body thud and a tyre squeak.
    Bump,
    /// A crash: the impact, the metal scrape of the sliding bike, a
    /// fading spin of the free wheel.
    Crash,
    /// Back on the bike: the cleats click in.
    Remount,
    /// The proximity cue (12D): a soft bell.
    Proximity,
    /// A buckled wheel's rim rubbing the brake once per turn (spec §14
    /// Phase 12E).
    Rub,
    /// The ride photographer's photo (spec §2.11): the flash's capacitor
    /// pop, the shutter's two clicks (open, close) and the flash
    /// recharging with a faint rising whine.
    Shutter,
    /// Over a pothole or an edge break (spec Phase 8 Q12): the tyre's
    /// hollow thump on the hole's far edge and a short rattle of the bike.
    Pothole,
    /// Over a shallow, small pothole (Phase 8 Q12, v5.68): a lighter,
    /// shorter thump without the rattle.
    Dip,
    /// Over an open crack or into an alligator area (Phase 8 Q12): a dull
    /// tick of the tyre and a faint rattle.
    Crack,
    /// A car's short honk (spec 18E T7; mostly polite, some realism,
    /// lunatics): two slightly detuned reeds.
    Horn,
    /// A lorry's or bus's air horn: lower and longer.
    AirHorn,
    /// A vehicle passing close: the air pushed aside, rising and falling.
    PassWhoosh,
    /// A vehicle closing in from behind (the proximity cue of 18B): a soft,
    /// low two-note tick, quieter than the riders' bell.
    VehicleBehind,
    /// A UFO darting away (spec 18E T9): a falling sci-fi sweep over a
    /// rushing whoosh.
    UfoWhoosh,
    /// The room of a planned ride the rider subscribed to is open (spec
    /// 3.2.8 stage 9): two soft bell notes, below speech.
    RideOpens,
    /// A test tone on a bus (`audio.play test-music` …).
    Test(Bus),
    /// The start's announcer speaking a call (spec 6.2 *Start pen*; a
    /// clip, [`crate::announcer`]).
    Announce(ocw_sim::event::Announcer, ocw_sim::event::StartCall),
}

impl Cue {
    /// The names `audio.play` takes.
    pub const NAMES: [(&'static str, Cue); 32] = [
        ("move", Cue::UiMove),
        ("value", Cue::UiValue),
        ("confirm", Cue::UiConfirm),
        ("back", Cue::UiBack),
        ("beep", Cue::CountdownBeep),
        ("go", Cue::CountdownGo),
        ("finish", Cue::Finish),
        ("step", Cue::WorkoutStep),
        ("shift", Cue::GearShift),
        ("chime", Cue::GodChime),
        ("wing", Cue::WingBeat),
        ("hoof", Cue::Hoof),
        ("bump", Cue::Bump),
        ("crash", Cue::Crash),
        ("remount", Cue::Remount),
        ("proximity", Cue::Proximity),
        ("rub", Cue::Rub),
        ("shutter", Cue::Shutter),
        ("pothole", Cue::Pothole),
        ("dip", Cue::Dip),
        ("crack", Cue::Crack),
        ("horn", Cue::Horn),
        ("air-horn", Cue::AirHorn),
        ("whoosh", Cue::PassWhoosh),
        ("vehicle-behind", Cue::VehicleBehind),
        ("ufo-whoosh", Cue::UfoWhoosh),
        ("ride-opens", Cue::RideOpens),
        ("test-music", Cue::Test(Bus::Music)),
        ("test-effects", Cue::Test(Bus::Effects)),
        ("test-voice", Cue::Test(Bus::Voice)),
        ("test-others", Cue::Test(Bus::Others)),
        ("test", Cue::Test(Bus::Effects)),
    ];

    pub fn parse(s: &str) -> Option<Cue> {
        Self::NAMES
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(s))
            .map(|(_, c)| *c)
    }

    pub fn bus(self) -> Bus {
        match self {
            Cue::Test(b) => b,
            _ => Bus::Effects,
        }
    }

    /// Length in seconds.
    pub fn duration_s(self) -> f32 {
        match self {
            Cue::UiMove | Cue::UiValue => 0.04,
            Cue::UiConfirm | Cue::UiBack => 0.12,
            Cue::CountdownBeep => 0.2,
            Cue::CountdownGo => 0.6,
            Cue::Finish => 1.4,
            Cue::WorkoutStep => 0.32,
            Cue::GearShift => 0.09,
            Cue::GodChime => 1.3,
            Cue::WingBeat => 0.38,
            Cue::Hoof => 0.14,
            Cue::Bump => 0.35,
            Cue::Crash => 1.6,
            Cue::Remount => 0.3,
            Cue::Proximity => 0.5,
            Cue::Rub => 0.06,
            Cue::Pothole => 0.3,
            Cue::Dip => 0.16,
            Cue::Crack => 0.09,
            Cue::Shutter => 0.45,
            Cue::Horn => 0.32,
            Cue::AirHorn => 0.7,
            Cue::PassWhoosh => 1.1,
            Cue::VehicleBehind => 0.36,
            Cue::UfoWhoosh => 1.5,
            Cue::RideOpens => 1.3,
            Cue::Test(_) => 0.8,
            Cue::Announce(v, c) => crate::announcer::clip_duration_s(v, c),
        }
    }
}

/// A sine tone with a short attack and an exponential decay, starting at
/// `start` s and lasting `len` s; `t` is the cue's time.
fn tone(t: f32, start: f32, len: f32, freq: f32, amp: f32) -> f32 {
    let x = t - start;
    if !(0.0..len).contains(&x) {
        return 0.0;
    }
    let attack = (x / 0.004).min(1.0);
    let release = ((len - x) / 0.01).min(1.0);
    let decay = (-x * 3.0 / len).exp();
    amp * attack * release * decay * (2.0 * PI * freq * x).sin()
}

/// A bell-like note: a sine with a soft inharmonic partial.
fn bell(t: f32, start: f32, len: f32, freq: f32, amp: f32) -> f32 {
    tone(t, start, len, freq, amp) + tone(t, start, len * 0.5, freq * 2.76, amp * 0.25)
}

/// A playing cue.
#[derive(Debug, Clone)]
pub struct CueVoice {
    pub cue: Cue,
    /// Samples played so far.
    pos: usize,
    noise: Noise,
    filter: Svf,
}

impl CueVoice {
    pub fn new(cue: Cue, sample_rate: f32) -> Self {
        Self {
            cue,
            pos: 0,
            noise: Noise::new(0xC0E5 + cue.duration_s().to_bits()),
            filter: match cue {
                Cue::WingBeat => Svf::new(380.0, 0.8, sample_rate),
                Cue::Hoof | Cue::Bump | Cue::Pothole => Svf::new(240.0, 0.9, sample_rate),
                Cue::Dip => Svf::new(420.0, 0.9, sample_rate),
                Cue::Crack => Svf::new(900.0, 1.2, sample_rate),
                Cue::Crash => Svf::new(3200.0, 1.5, sample_rate),
                Cue::PassWhoosh => Svf::new(900.0, 0.8, sample_rate),
                Cue::UfoWhoosh => Svf::new(1400.0, 0.9, sample_rate),
                _ => Svf::new(2600.0, 2.0, sample_rate),
            },
        }
    }

    pub fn done(&self, sample_rate: f32) -> bool {
        self.pos as f32 >= self.cue.duration_s() * sample_rate
    }

    /// The next sample (mono, within about ±0.6).
    pub fn sample(&mut self, sample_rate: f32) -> f32 {
        let t = self.pos as f32 / sample_rate;
        self.pos += 1;
        match self.cue {
            Cue::UiMove => tone(t, 0.0, 0.04, 1500.0, 0.18),
            Cue::UiValue => tone(t, 0.0, 0.04, 2100.0, 0.16),
            Cue::UiConfirm => tone(t, 0.0, 0.06, 880.0, 0.2) + tone(t, 0.05, 0.07, 1320.0, 0.2),
            Cue::UiBack => tone(t, 0.0, 0.06, 990.0, 0.18) + tone(t, 0.05, 0.07, 660.0, 0.18),
            Cue::CountdownBeep => tone(t, 0.0, 0.2, 880.0, 0.4) + tone(t, 0.0, 0.2, 1760.0, 0.08),
            // The clips peak near full scale: about the level of the
            // loudest cues.
            Cue::Announce(v, c) => 0.6 * crate::announcer::clip_sample(v, c, t),
            Cue::CountdownGo => tone(t, 0.0, 0.6, 1760.0, 0.4) + tone(t, 0.0, 0.6, 880.0, 0.15),
            // C6 E6 G6 C7, overlapping.
            Cue::Finish => {
                bell(t, 0.0, 0.9, 1046.5, 0.25)
                    + bell(t, 0.13, 0.9, 1318.5, 0.25)
                    + bell(t, 0.26, 0.9, 1568.0, 0.25)
                    + bell(t, 0.39, 1.0, 2093.0, 0.3)
            }
            Cue::WorkoutStep => bell(t, 0.0, 0.16, 660.0, 0.3) + bell(t, 0.15, 0.17, 990.0, 0.3),
            Cue::GearShift => {
                // Two clicks of filtered noise and a low clunk.
                let n = self.noise.white();
                let band = self.filter.process(n).band;
                let click = |at: f32| {
                    let x = t - at;
                    if x >= 0.0 { (-x / 0.003).exp() } else { 0.0 }
                };
                band * 1.2 * (click(0.0) + 0.8 * click(0.035)) + tone(t, 0.035, 0.05, 180.0, 0.25)
            }
            // A sparkling run up (G6 C7 E7 G7 C8) over a soft C6.
            Cue::GodChime => {
                bell(t, 0.0, 1.2, 1046.5, 0.12)
                    + bell(t, 0.0, 0.5, 1568.0, 0.16)
                    + bell(t, 0.08, 0.5, 2093.0, 0.16)
                    + bell(t, 0.16, 0.6, 2637.0, 0.15)
                    + bell(t, 0.24, 0.7, 3136.0, 0.14)
                    + bell(t, 0.32, 0.9, 4186.0, 0.13)
            }
            // Air pushed down: low-passed noise swelling and fading.
            Cue::WingBeat => {
                let n = self.noise.white();
                let low = self.filter.process(n).low;
                let env = (t / 0.12).min(1.0) * (-(t - 0.12).max(0.0) / 0.08).exp();
                low * 0.5 * env
            }
            // A soft, low thud through cloth: a 75 Hz knock dying away and
            // a little low-passed noise (muffled: nothing above ~250 Hz).
            Cue::Hoof => {
                let n = self.noise.white();
                let low = self.filter.process(n).low;
                let env = (t / 0.004).min(1.0) * (-t / 0.03).exp();
                tone(t, 0.0, 0.14, 75.0, 0.32) + low * 0.6 * env
            }
            // A body thud (low knock and muffled noise) and a short tyre
            // squeak gliding down.
            Cue::Bump => {
                let n = self.noise.white();
                let low = self.filter.process(n).low;
                let env = (t / 0.003).min(1.0) * (-t / 0.05).exp();
                let squeak = if (0.04..0.2).contains(&t) {
                    let x = t - 0.04;
                    let f = 2400.0 - 2500.0 * x;
                    0.08 * (-x / 0.06).exp() * (2.0 * PI * f * x).sin()
                } else {
                    0.0
                };
                tone(t, 0.0, 0.25, 85.0, 0.45) + low * 0.7 * env + squeak
            }
            // The impact, then the scrape of metal on asphalt fading, and
            // the free wheel ticking slower and slower.
            Cue::Crash => {
                let n = self.noise.white();
                let band = self.filter.process(n).band;
                let impact = (t / 0.002).min(1.0) * (-t / 0.08).exp();
                let scrape = if t > 0.08 {
                    let x = t - 0.08;
                    (x / 0.05).min(1.0)
                        * (-x / 0.45).exp()
                        * (1.0 + 0.4 * (2.0 * PI * 23.0 * t).sin())
                } else {
                    0.0
                };
                let rate = 14.0 * (-t / 0.9).exp() + 2.0;
                let x = (t * rate).fract() / rate;
                let tick = if t > 0.3 {
                    (-x / 0.0015).exp() * 0.25
                } else {
                    0.0
                };
                tone(t, 0.0, 0.3, 60.0, 0.5) + n * 0.5 * impact + band * (0.35 * scrape + tick)
            }
            // Two cleats clicking in.
            Cue::Remount => {
                let n = self.noise.white();
                let band = self.filter.process(n).band;
                let click = |at: f32| {
                    let x = t - at;
                    if x >= 0.0 { (-x / 0.004).exp() } else { 0.0 }
                };
                band * 1.1 * (click(0.0) + click(0.16)) + tone(t, 0.0, 0.04, 1800.0, 0.06)
            }
            Cue::Proximity => bell(t, 0.0, 0.5, 1318.5, 0.12),
            // G5, then C6 while it rings on: no clip, no sharp start.
            Cue::RideOpens => {
                let swell = (t / 0.03).min(1.0);
                swell * (bell(t, 0.0, 0.9, 784.0, 0.09) + bell(t, 0.22, 1.08, 1046.5, 0.08))
            }
            // Two reeds a little apart (a car horn's major third, ~420 and
            // ~510 Hz, rich in harmonics), on and off sharply.
            Cue::Horn => {
                let env = (t / 0.01).min(1.0) * ((0.32 - t) / 0.02).clamp(0.0, 1.0);
                let reed = |f: f32| {
                    let x = (f * t).fract();
                    // A clipped saw: bright and brassy.
                    ((2.0 * x - 1.0) * 1.6).clamp(-1.0, 1.0)
                };
                0.09 * env * (reed(420.0) + reed(512.0))
            }
            // An air horn: a low chord with a slow onset.
            Cue::AirHorn => {
                let env = (t / 0.06).min(1.0) * ((0.7 - t) / 0.08).clamp(0.0, 1.0);
                let reed = |f: f32| {
                    let x = (f * t).fract();
                    ((2.0 * x - 1.0) * 1.3).clamp(-1.0, 1.0)
                };
                0.08 * env * (reed(185.0) + reed(233.0) + 0.6 * reed(277.0))
            }
            // Noise swelling as the vehicle comes level and fading as it
            // goes, its band falling (the air's Doppler).
            Cue::PassWhoosh => {
                let n = self.noise.white();
                let band = self.filter.process(n).band;
                let x = t / 1.1;
                let env = (x * std::f32::consts::PI).sin().powi(2) * (1.0 - x).powf(0.5);
                band * 0.55 * env
            }
            Cue::VehicleBehind => tone(t, 0.0, 0.16, 392.0, 0.07) + tone(t, 0.16, 0.2, 330.0, 0.07),
            // A sweep falling from 1.8 kHz to 200 Hz over a rushing noise:
            // gone faster than the ear can follow.
            Cue::UfoWhoosh => {
                let x = t / 1.5;
                let env = (x / 0.05).min(1.0) * (1.0 - x).max(0.0).powf(1.5);
                // The sweep's phase: the integral of f(t) = 1800 e^{-k t}.
                let k = (1800.0f32 / 200.0).ln() / 1.5;
                let phase = 1800.0 / k * (1.0 - (-k * t).exp());
                let sweep = (2.0 * PI * phase).sin();
                let n = self.noise.white();
                let band = self.filter.process(n).band;
                env * (0.12 * sweep + 0.4 * band * (1.0 - x))
            }
            // The tyre hits the hole's far edge: a low hollow thump (two
            // knocks: front and rear wheel), then the bike rattling.
            Cue::Pothole => {
                let n = self.noise.white();
                let low = self.filter.process(n).low;
                let knock = |at: f32, tau: f32| {
                    let x = t - at;
                    if x >= 0.0 {
                        (x / 0.003).min(1.0) * (-x / tau).exp()
                    } else {
                        0.0
                    }
                };
                let rattle = if t > 0.03 {
                    let x = t - 0.03;
                    n * 0.05 * (-x / 0.05).exp() * (0.6 + 0.4 * (2.0 * PI * 31.0 * t).sin())
                } else {
                    0.0
                };
                tone(t, 0.0, 0.22, 70.0, 0.42)
                    + tone(t, 0.11, 0.16, 82.0, 0.22)
                    + low * 0.8 * (knock(0.0, 0.04) + 0.5 * knock(0.11, 0.03))
                    + rattle
            }
            // A shallow hole: one light knock of the tyre dropping in and a
            // softer one coming out, no rattle.
            Cue::Dip => {
                let n = self.noise.white();
                let low = self.filter.process(n).low;
                let knock = |at: f32, tau: f32| {
                    let x = t - at;
                    if x >= 0.0 {
                        (x / 0.002).min(1.0) * (-x / tau).exp()
                    } else {
                        0.0
                    }
                };
                tone(t, 0.0, 0.12, 105.0, 0.22)
                    + tone(t, 0.07, 0.08, 120.0, 0.1)
                    + low * 0.55 * (knock(0.0, 0.025) + 0.4 * knock(0.07, 0.02))
            }
            // A dull tick of the tyre over the crack and a faint rattle.
            Cue::Crack => {
                let n = self.noise.white();
                let band = self.filter.process(n).band;
                band * 0.7 * (t / 0.002).min(1.0) * (-t / 0.015).exp()
                    + tone(t, 0.0, 0.06, 140.0, 0.12)
            }
            // A short scratchy tick: the rim brushing the brake pad.
            Cue::Rub => {
                let n = self.noise.white();
                let band = self.filter.process(n).band;
                band * 0.9 * (t / 0.002).min(1.0) * (-t / 0.012).exp()
                    + tone(t, 0.0, 0.03, 2400.0, 0.04)
            }
            Cue::Shutter => {
                let n = self.noise.white();
                let band = self.filter.process(n).band;
                let click = |at: f32, tau: f32| {
                    let x = t - at;
                    if x >= 0.0 { (-x / tau).exp() } else { 0.0 }
                };
                // The pop of the flash, the shutter open and closed.
                let pop = n * 0.35 * click(0.0, 0.002);
                let clicks = band * (1.1 * click(0.004, 0.004) + 0.9 * click(0.07, 0.005));
                // The flash recharging: a faint whine gliding up.
                let whine = if (0.1..0.45).contains(&t) {
                    let x = t - 0.1;
                    let f = 2200.0 + 5200.0 * x;
                    0.025
                        * (x / 0.05).min(1.0)
                        * ((0.35 - x) / 0.1).min(1.0)
                        * (2.0 * PI * f * x).sin()
                } else {
                    0.0
                };
                pop + clicks + tone(t, 0.07, 0.04, 900.0, 0.08) + whine
            }
            Cue::Test(Bus::Music) => tone(t, 0.0, 0.8, 440.0, 0.3) + tone(t, 0.0, 0.8, 554.4, 0.2),
            Cue::Test(Bus::Effects) => tone(t, 0.0, 0.8, 660.0, 0.35),
            Cue::Test(Bus::Voice) => {
                tone(t, 0.0, 0.8, 330.0, 0.35) + tone(t, 0.0, 0.8, 990.0, 0.08)
            }
            Cue::Test(Bus::Others) => {
                // A freehub ticking 14 times a second (another rider
                // coasting), with a soft tone under it.
                let n = self.noise.white();
                let band = self.filter.process(n).band;
                let x = (t * 14.0).fract() / 14.0;
                band * 0.9 * (-x / 0.0015).exp() + tone(t, 0.0, 0.8, 880.0, 0.12)
            }
        }
    }
}

/// What the menu showed in a frame, for [`menu_cue`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MenuSnapshot {
    pub open: bool,
    pub title: String,
    /// The page stack depth is not in the view; the title tells pages
    /// apart well enough.
    pub focused: usize,
    /// The focused item's label (a value change shows in it).
    pub label: String,
}

/// The UI cue for the menu's change from `prev` to `now`, if any:
/// opening / a new page = confirm, closing = back, a moved focus = move,
/// a changed value on the same row = value.
pub fn menu_cue(prev: &MenuSnapshot, now: &MenuSnapshot) -> Option<Cue> {
    match (prev.open, now.open) {
        (false, false) => None,
        (false, true) => Some(Cue::UiConfirm),
        (true, false) => Some(Cue::UiBack),
        (true, true) if prev.title != now.title => Some(Cue::UiConfirm),
        (true, true) if prev.focused != now.focused => Some(Cue::UiMove),
        (true, true) if prev.label != now.label => Some(Cue::UiValue),
        _ => None,
    }
}

/// The announcer's cue for the start's call changing from `prev` to `now`
/// (spec 6.2 *Start pen*: the HUD's call; spoken once, in the event's
/// voice).
pub fn start_call_cue(
    prev: Option<ocw_sim::event::StartCall>,
    now: Option<ocw_sim::event::StartCall>,
    voice: ocw_sim::event::Announcer,
) -> Option<Cue> {
    if prev == now {
        return None;
    }
    now.map(|c| Cue::Announce(voice, c))
}

/// The finish chime: the results panel came up.
pub fn finish_cue(prev_results: bool, now_results: bool) -> Option<Cue> {
    (!prev_results && now_results).then_some(Cue::Finish)
}

/// What the contact cues watch between frames (spec §14 Phase 12C).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContactWatch {
    wobbling: std::collections::BTreeSet<u32>,
    down: std::collections::BTreeMap<u32, bool>,
    near: bool,
}

/// A rider as the contact cues see it: id, the local rider, metres from
/// the local rider, the wobble (rad), the crash phase (remounting?).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContactRider {
    pub id: u32,
    pub is_local: bool,
    pub distance_m: f64,
    pub wobble: f64,
    pub crash: Option<bool>,
}

/// Bumps within this distance of the local rider are heard (m) …
pub const BUMP_HEARD_M: f64 = 15.0;
/// … and crashes within this one.
pub const CRASH_HEARD_M: f64 = 40.0;

/// A contact cue and where it is heard (spec §14 Phase 12C): `from` is
/// the other rider whose bump or crash it is – placed in space where that
/// rider is ([`super::spatial`]) –, `None` the own rider's sounds and the
/// proximity bell (in the centre, not placed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContactCue {
    pub cue: Cue,
    pub from: Option<u32>,
}

/// The contact cues for this frame (spec §14 Phase 12C): a bump when a
/// rider starts to wobble, a crash when one goes down (the own rider, or
/// others close by), the cleats when the own rider remounts, the bell
/// when someone comes close (the proximity cue, 12D). The others' bumps
/// and crashes carry their rider (placed in space); one the own rider
/// has in the same frame stands for the others' of that kind (the same
/// contact: the other rider is at the own shoulder).
pub fn contact_cues(
    watch: &mut ContactWatch,
    riders: &[ContactRider],
    proximity: Option<i32>,
) -> Vec<ContactCue> {
    let mut own = Vec::new();
    let mut others = Vec::new();
    let mut wobbling = std::collections::BTreeSet::new();
    let mut down = std::collections::BTreeMap::new();
    for r in riders {
        let heard = |m: f64| r.is_local || r.distance_m.abs() < m;
        let mut push = |cue: Cue| {
            if r.is_local {
                own.push(cue);
            } else {
                others.push(ContactCue {
                    cue,
                    from: Some(r.id),
                });
            }
        };
        if r.wobble != 0.0 {
            wobbling.insert(r.id);
            if !watch.wobbling.contains(&r.id) && heard(BUMP_HEARD_M) {
                push(Cue::Bump);
            }
        }
        if let Some(remounting) = r.crash {
            down.insert(r.id, remounting);
            match watch.down.get(&r.id) {
                None if !remounting && heard(CRASH_HEARD_M) => push(Cue::Crash),
                Some(false) if remounting && r.is_local => push(Cue::Remount),
                _ => {}
            }
        }
    }
    let near = proximity.is_some();
    if near && !watch.near {
        own.push(Cue::Proximity);
    }
    own.dedup();
    others.retain(|c| !own.contains(&c.cue));
    *watch = ContactWatch {
        wobbling,
        down,
        near,
    };
    own.into_iter()
        .map(|cue| ContactCue { cue, from: None })
        .chain(others)
        .collect()
}

/// The wheel's circumference the rub ticks once per turn of (m).
pub const RUB_CIRCUMFERENCE_M: f64 = 2.1;

/// Rub ticks per second of a buckled wheel (`bent` 0–1, the worse wheel)
/// at `speed_mps` (spec §14 Phase 12E): one per turn, none when true or
/// nearly standing.
pub fn rub_hz(bent: f32, speed_mps: f64) -> f64 {
    if bent <= 0.0 || speed_mps < 1.0 {
        0.0
    } else {
        speed_mps / RUB_CIRCUMFERENCE_M
    }
}

/// The workout cue: the session's change counter (starts, step changes,
/// end, stop; `WorkoutSession::lap_count`) grew.
pub fn workout_cue(prev_count: u64, now_count: u64) -> Option<Cue> {
    (now_count > prev_count).then_some(Cue::WorkoutStep)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    /// The tone of a room that opens is soft: well below the announcer's
    /// speech and the countdown at any moment, it starts and ends without a
    /// click, and the effects' volume and the mute hold for it.
    #[test]
    fn the_tone_of_a_ride_that_opens_is_softer_than_speech() {
        use crate::mix::Mix;
        let play = |cue: Cue| {
            let mut v = CueVoice::new(cue, SR);
            let mut out = Vec::new();
            while !v.done(SR) {
                out.push(v.sample(SR));
            }
            out
        };
        // The loudest 50 ms.
        let loud = |s: &[f32]| {
            s.chunks(2400)
                .map(|c| (c.iter().map(|x| x * x).sum::<f32>() / c.len() as f32).sqrt())
                .fold(0.0, f32::max)
        };
        let tone = play(Cue::RideOpens);
        let speech = play(Cue::Announce(
            ocw_sim::event::Announcer::default(),
            ocw_sim::event::StartCall::Count(3),
        ));
        assert!(loud(&tone) > 0.02, "{}", loud(&tone));
        assert!(
            loud(&tone) < 0.6 * loud(&speech),
            "{} {}",
            loud(&tone),
            loud(&speech)
        );
        assert!(loud(&tone) < 0.5 * loud(&play(Cue::CountdownBeep)));
        let peak = tone.iter().fold(0.0f32, |a, x| a.max(x.abs()));
        assert!(peak < 0.25, "{peak}");
        assert!(tone[..48].iter().all(|x| x.abs() < 0.02), "no click");
        assert!(tone[tone.len() - 480..].iter().all(|x| x.abs() < 0.02));
        assert_eq!(Cue::RideOpens.bus(), Bus::Effects);
        let gain = |m: Mix| m.gains().get(Bus::Effects);
        assert_eq!(
            gain(Mix {
                mute: true,
                ..Mix::default()
            }),
            0.0
        );
        assert_eq!(
            gain(Mix {
                effects: 0,
                ..Mix::default()
            }),
            0.0
        );
    }

    #[test]
    fn contact_cues_bump_crash_remount_and_proximity() {
        let mut w = ContactWatch::default();
        let r = |id, is_local, distance_m, wobble, crash| ContactRider {
            id,
            is_local,
            distance_m,
            wobble,
            crash,
        };
        let own = |cue| ContactCue { cue, from: None };
        let of = |cue, id| ContactCue {
            cue,
            from: Some(id),
        };
        assert!(contact_cues(&mut w, &[r(1, true, 0.0, 0.0, None)], None).is_empty());
        // A bump of the own rider; a far one is not heard.
        assert_eq!(
            contact_cues(
                &mut w,
                &[r(1, true, 0.0, 0.05, None), r(2, false, 90.0, 0.05, None)],
                None
            ),
            vec![own(Cue::Bump)]
        );
        assert!(
            contact_cues(&mut w, &[r(1, true, 0.0, 0.03, None)], None).is_empty(),
            "once"
        );
        // A crash close by (placed where rider 3 is), then the own rider
        // remounting (in the centre).
        assert_eq!(
            contact_cues(
                &mut w,
                &[
                    r(1, true, 0.0, 0.0, Some(false)),
                    r(3, false, 10.0, 0.0, Some(false))
                ],
                None
            ),
            vec![own(Cue::Crash)],
            "the own crash stands for the other's in the same frame"
        );
        assert_eq!(
            contact_cues(&mut w, &[r(1, true, 0.0, 0.0, Some(true))], None),
            vec![own(Cue::Remount)]
        );
        assert_eq!(
            contact_cues(&mut w, &[], Some(1)),
            vec![own(Cue::Proximity)]
        );
        assert!(contact_cues(&mut w, &[], Some(-1)).is_empty());
        // Others' bumps and crashes alone: each placed at its rider.
        let mut w = ContactWatch::default();
        assert_eq!(
            contact_cues(
                &mut w,
                &[
                    r(1, true, 0.0, 0.0, None),
                    r(4, false, 6.0, 0.08, None),
                    r(5, false, -12.0, 0.08, None),
                    r(6, false, 30.0, 0.0, Some(false)),
                    r(7, false, 45.0, 0.0, Some(false)),
                ],
                None
            ),
            vec![of(Cue::Bump, 4), of(Cue::Bump, 5), of(Cue::Crash, 6)]
        );
        // Their remount is not heard.
        assert!(contact_cues(&mut w, &[r(6, false, 30.0, 0.0, Some(true))], None).is_empty());
    }

    fn snap(open: bool, title: &str, focused: usize, label: &str) -> MenuSnapshot {
        MenuSnapshot {
            open,
            title: title.into(),
            focused,
            label: label.into(),
        }
    }

    #[test]
    fn menu_changes_pick_the_ui_cue() {
        let closed = MenuSnapshot::default();
        let top = snap(true, "Open Cycling World", 0, "Resume");
        assert_eq!(menu_cue(&closed, &closed), None);
        assert_eq!(menu_cue(&closed, &top), Some(Cue::UiConfirm));
        assert_eq!(menu_cue(&top, &closed), Some(Cue::UiBack));
        assert_eq!(menu_cue(&top, &top), None, "nothing changed");
        let moved = snap(true, "Open Cycling World", 1, "Ride");
        assert_eq!(menu_cue(&top, &moved), Some(Cue::UiMove));
        let page = snap(true, "Ride", 0, "Race");
        assert_eq!(menu_cue(&moved, &page), Some(Cue::UiConfirm));
        let a = snap(true, "Audio", 0, "Master volume:  < 80 >");
        let b = snap(true, "Audio", 0, "Master volume:  < 85 >");
        assert_eq!(menu_cue(&a, &b), Some(Cue::UiValue));
    }

    #[test]
    fn the_announcer_speaks_each_call_once() {
        use ocw_sim::event::{Announcer, StartCall};
        // The HUD's calls frame by frame through the last 2:05.
        let mut calls = Vec::new();
        let mut r = 125.0;
        while r > -3.0 {
            calls.push(StartCall::at(r));
            r -= 1.0 / 60.0;
        }
        let cues: Vec<Cue> = calls
            .windows(2)
            .filter_map(|w| start_call_cue(w[0], w[1], Announcer::Male))
            .collect();
        let mut want = vec![StartCall::TwoMinutes, StartCall::OneMinute];
        want.extend((1..=10).rev().map(StartCall::Count));
        want.push(StartCall::Go);
        assert_eq!(
            cues,
            want.into_iter()
                .map(|c| Cue::Announce(Announcer::Male, c))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn finish_and_workout_cues_fire_on_the_change() {
        assert_eq!(finish_cue(false, true), Some(Cue::Finish));
        assert_eq!(finish_cue(true, true), None);
        assert_eq!(finish_cue(true, false), None);
        assert_eq!(workout_cue(2, 3), Some(Cue::WorkoutStep));
        assert_eq!(workout_cue(3, 3), None);
        // A new session (counter reset) is not a step.
        assert_eq!(workout_cue(5, 0), None);
    }

    #[test]
    fn cues_parse_and_route_to_their_bus() {
        for (name, cue) in Cue::NAMES {
            assert_eq!(Cue::parse(name), Some(cue));
        }
        assert_eq!(Cue::parse("nope"), None);
        assert_eq!(Cue::parse("test-voice").unwrap().bus(), Bus::Voice);
        assert_eq!(Cue::parse("test-others").unwrap().bus(), Bus::Others);
        assert_eq!(Cue::Finish.bus(), Bus::Effects);
    }

    #[test]
    fn a_buckled_wheel_rubs_once_per_turn() {
        assert_eq!(rub_hz(0.0, 9.0), 0.0);
        assert_eq!(rub_hz(0.5, 0.5), 0.0);
        assert!((rub_hz(0.5, 8.4) - 4.0).abs() < 1e-9);
        assert_eq!(Cue::parse("rub"), Some(Cue::Rub));
    }

    /// Every cue makes a sound, stays in range and ends.
    #[test]
    fn every_cue_sounds_and_ends() {
        for (name, cue) in Cue::NAMES {
            let mut v = CueVoice::new(cue, SR);
            let mut peak = 0.0f32;
            let mut n = 0;
            while !v.done(SR) {
                let s = v.sample(SR);
                assert!(s.is_finite());
                peak = peak.max(s.abs());
                n += 1;
            }
            assert!(peak > 0.05 && peak < 1.0, "{name}: peak {peak}");
            assert_eq!(n, (cue.duration_s() * SR).ceil() as usize, "{name}");
        }
    }
}
