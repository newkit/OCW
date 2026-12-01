//! The echo test page for both apps (spec 7.1.14): Settings → Audio,
//! voice → Voice → Devices and options → *Echo test*, also `Shift+E`
//! (`keys.echo_test`) and `menu echo-test`; usable on the start screen,
//! on a solo ride and while riding with others.
//!
//! While the page is open the app's microphone is open ([`EchoTestHost`]:
//! cpal on the desktop, `getUserMedia` in the browser – asked only now)
//! and every frame its samples go into the pure
//! [`ocw_voice::echo_test::EchoTest`]; the page shows
//!
//! - the **status line**: the warning (no input, clipping, too quiet) or
//!   what to do ("Speak - the bar should move into the green range");
//! - two **strips** ([`ocw_render::echo_scope`]): the microphone (level
//!   in dBFS with peak hold, clip lamp, the voice threshold `voice.gate_db`,
//!   the speaking lamp, the waveform, the device and its rate) and the
//!   playback or the echo the server's Echo bot sent back (level,
//!   waveform, the speaker, the voice volume, the round trip);
//! - the **rows** (`ocw_client::menu::voice::echo_test_rows`): *Record
//!   and play back* (5 s, played back locally), *Test via server* (the
//!   server's Echo bot, [`EchoServerLink`] to the app's voice driver), the
//!   threshold, the devices, the Echo rider on the road.
//!
//! Closing the page closes the microphone. `voice.echo-test` drives it
//! from the console (`record`, `server`, `stop`, `state`), and
//! `voice.echo-test-fake` feeds a made-up microphone (a tone,
//! speech-like bursts, clipping, too quiet, silence; `--echo MS` also a
//! simulated Echo bot) for scenes and tests without a device.

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::pages as sub;
use ocw_client::voice::{EchoPageInfo, EchoPageMode, ServerEcho};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_render::echo_scope::{EchoScope, EchoScopeView, ScopeMeter, ScopeStrip};
use ocw_voice::echo_test::{self as et, Clip, EchoTest, Mode};

use crate::menu::MenuState;
use crate::settings::UserSettings;
use ocw_client::menu::model::Page;

/// What the app's microphone delivered since the last frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EchoCapture {
    /// Mono, −1 … 1.
    pub samples: Vec<f32>,
    pub rate: u32,
    /// The microphone and the speaker as opened ("" not known yet).
    pub input: String,
    pub output: String,
    /// The microphone could not be opened (why).
    pub error: Option<String>,
    /// Something the user must do first (a browser that needs a tap
    /// before it plays or records sound).
    pub hint: Option<String>,
}

/// The app's microphone and playback for the page.
#[derive(Resource, Clone, Copy)]
pub struct EchoTestHost {
    /// Opens the microphone (`None`: the system's default) and the voice
    /// output (`None`: the default).
    pub start: fn(&mut World, Option<String>, Option<String>),
    /// Closes both.
    pub stop: fn(&mut World),
    pub take: fn(&mut World) -> EchoCapture,
    /// Plays a clip on the voice output at a volume (1 = 100 %).
    pub play: fn(&mut World, &Clip, f32),
    pub stop_play: fn(&mut World),
}

impl Default for EchoTestHost {
    fn default() -> Self {
        Self {
            start: |_, _, _| {},
            stop: |_| {},
            take: |_| EchoCapture {
                error: Some("this app has no microphone".into()),
                ..Default::default()
            },
            play: |_, _, _| {},
            stop_play: |_| {},
        }
    }
}

/// Between the page and the app's voice driver
/// (`ocw_client::voice::VoiceDriver::echo_page_server`): the page wants
/// the server test; the driver says whether it can run and hands over
/// what the Echo bot sent back.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct EchoServerLink {
    pub want: bool,
    pub state: ServerEcho,
    pub returned: Vec<f32>,
    pub rate: u32,
    /// Dev: the made-up microphone (48 kHz) for the call while the server
    /// test runs without `--echo` (`voice.echo-test-fake speech`: the real
    /// Echo bot hears it).
    pub test_mic: Vec<f32>,
}

/// A made-up microphone (`voice.echo-test-fake`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fake {
    Tone,
    Speech,
    Loud,
    Quiet,
    Silence,
}

impl Fake {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "tone" => Self::Tone,
            "speech" => Self::Speech,
            "loud" => Self::Loud,
            "quiet" => Self::Quiet,
            "silence" => Self::Silence,
            _ => return None,
        })
    }

    /// Sample `i` at `rate`.
    pub fn sample(self, i: u64, rate: u32) -> f32 {
        let t = i as f64 / f64::from(rate);
        let tone = |hz: f64| (std::f64::consts::TAU * hz * t).sin() as f32;
        // Syllables: 0.18 s on, pauses of 0.08 – 0.35 s, a word every
        // 1.4 s, the pitch gliding.
        let syllable = || {
            let word = t % 1.4;
            let k = (t / 0.26).floor();
            let on = word < 1.0 && (t % 0.26) < 0.18;
            let env = if on {
                (std::f64::consts::PI * (t % 0.26) / 0.18).sin()
            } else {
                0.0
            };
            let pitch = 160.0 + 40.0 * (k * 1.7).sin();
            (env as f32) * (0.7 * tone(pitch) + 0.3 * tone(pitch * 2.0))
        };
        match self {
            // −18 dBFS RMS.
            Self::Tone => 0.178 * tone(440.0),
            Self::Speech => 0.45 * syllable(),
            Self::Loud => (1.6 * syllable()).clamp(-1.0, 1.0),
            Self::Quiet => 0.008 * syllable(),
            Self::Silence => 0.0,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct FakeMic {
    kind: Option<Fake>,
    /// Samples made so far (48 kHz).
    made: u64,
    since: Option<f64>,
    /// A simulated Echo bot: the delay (ms) and its line.
    echo_ms: Option<u32>,
    line: std::collections::VecDeque<f32>,
}

/// The page's state.
#[derive(Resource, Default)]
pub struct EchoTestState {
    test: EchoTest,
    /// The page is open and the microphone asked for.
    running: bool,
    /// The devices it was opened with.
    devices: (Option<String>, Option<String>),
    input: String,
    output: String,
    rate: u32,
    error: Option<String>,
    hint: Option<String>,
    fake: FakeMic,
    /// The rows' state.
    pub page: EchoPageInfo,
    /// The clip being played (the app's playback runs).
    playing: bool,
}

pub struct EchoTestPlugin;

impl Plugin for EchoTestPlugin {
    fn build(&self, app: &mut App) {
        crate::configure_sets(app);
        app.init_resource::<EchoTestState>()
            .init_resource::<EchoServerLink>()
            .init_resource::<EchoScope>()
            .add_systems(Update, drive.in_set(crate::ViewExtrasSet));
        if !app.world().contains_resource::<EchoTestHost>() {
            app.init_resource::<EchoTestHost>();
        }
        app.console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("voice.echo-test")
                .about("The echo test page (spec 7.1.14): open it, record and play back 5 s, test via the server's Echo bot, stop, or print its state")
                .arg(
                    Arg::new("action")
                        .value_parser(["open", "record", "server", "stop", "state"])
                        .default_value("open"),
                ),
            |world, m| {
                let action = m
                    .get_one::<String>("action")
                    .map_or("open", String::as_str)
                    .to_owned();
                command(world, &action)
            },
        ))
        .console_command(ConsoleCommand::new(
            // User: it changes nothing but the own page (and, in its server
            // test, what the own microphone sends) – the end-to-end test
            // runs it on a remote server.
            Permission::User,
            Command::new("voice.echo-test-fake")
                .about("A made-up microphone for the echo test page (scenes, tests): tone (-18 dBFS), speech, loud (clipping), quiet, silence or off; --echo MS also a simulated Echo bot")
                .arg(
                    Arg::new("signal")
                        .required(true)
                        .value_parser(["tone", "speech", "loud", "quiet", "silence", "off"]),
                )
                .arg(
                    Arg::new("echo")
                        .long("echo")
                        .value_parser(clap::value_parser!(u32))
                        .help("a simulated Echo bot sends the microphone back after MS"),
                ),
            |world, m| {
                let kind = m.get_one::<String>("signal").and_then(|s| Fake::parse(s));
                let echo = m.get_one::<u32>("echo").copied().map(|ms| ms.min(2_000));
                let mut s = world.resource_mut::<EchoTestState>();
                s.fake = FakeMic {
                    kind,
                    echo_ms: echo.filter(|_| kind.is_some()),
                    ..Default::default()
                };
                // The page starts again with the new microphone.
                s.running = false;
                Ok(match (kind, echo) {
                    (None, _) => "echo test: the real microphone again".into(),
                    (Some(k), None) => format!("echo test: made-up microphone ({k:?})"),
                    (Some(k), Some(ms)) => {
                        format!("echo test: made-up microphone ({k:?}), simulated Echo bot {ms} ms")
                    }
                })
            },
        ));
    }
}

fn now(world: &World, fake: bool) -> f64 {
    if fake {
        crate::now(world)
    } else {
        world
            .get_resource::<Time<Real>>()
            .map_or(0.0, |t| t.elapsed_secs_f64())
    }
}

fn page_open(world: &World) -> bool {
    world
        .get_resource::<MenuState>()
        .and_then(|m| m.menu.page())
        == Some(Page::Sub(sub::Page::EchoTest))
}

fn setting_text(world: &World, key: &str) -> Option<String> {
    world
        .get_resource::<UserSettings>()
        .map(|s| s.value(key).to_string())
        .filter(|v| !v.is_empty() && v != "default")
}

fn setting_int(world: &World, key: &str, default: i64) -> i64 {
    match world.get_resource::<UserSettings>().map(|s| s.value(key)) {
        Some(ocw_client::settings::Value::Int(i)) => i,
        _ => default,
    }
}

fn command(world: &mut World, action: &str) -> Result<String, String> {
    if action == "open" {
        world.resource_mut::<ConsoleState>().queue("menu echo-test");
        return Ok(String::new());
    }
    if action == "state" {
        return Ok(state_json(world));
    }
    if !world.resource::<EchoTestState>().running {
        return Err("the echo test page is not open (menu echo-test, Shift+E)".into());
    }
    let fake = world.resource::<EchoTestState>().fake.kind.is_some();
    let t = now(world, fake);
    let host = *world.resource::<EchoTestHost>();
    let mut s = world.resource_mut::<EchoTestState>();
    let stop_play = s.playing;
    let reply = match action {
        "record" => {
            s.test.record(t);
            s.playing = false;
            "echo test: recording 5 s - speak now".to_owned()
        }
        "server" => {
            s.test.server(true, t);
            s.playing = false;
            "echo test: talking to the server's Echo bot".to_owned()
        }
        _ => {
            s.test.stop();
            s.playing = false;
            "echo test: stopped".to_owned()
        }
    };

    world.resource_mut::<EchoServerLink>().want = action == "server";
    if stop_play {
        (host.stop_play)(world);
    }
    Ok(reply)
}

/// The page's state as JSON (tests: `voice.echo-test state`).
pub fn state_json(world: &World) -> String {
    let s = world.resource::<EchoTestState>();
    let wave = s.test.input_wave.columns();
    let wave_peak = wave.iter().fold(0.0f32, |m, (lo, hi)| m.max(-lo).max(*hi));
    let out_wave = s.test.output_wave.columns();
    let out_peak = out_wave
        .iter()
        .fold(0.0f32, |m, (lo, hi)| m.max(-lo).max(*hi));
    let t = now(world, s.fake.kind.is_some());
    let v = serde_json::json!({
        "open": s.running,
        "mode": format!("{:?}", s.page.mode),
        "server": s.page.server.short(),
        "input": s.input,
        "output": s.output,
        "rate": s.rate,
        "error": s.error,
        "hint": s.hint,
        "level_db": s.test.input.level_db(),
        "rms_db": s.test.input.rms_db(),
        "hold_db": s.test.input.hold_db(),
        "clip": s.test.input.clipping(),
        "speaking": s.test.speaking(),
        "gate_db": s.test.gate.threshold_db,
        "warning": s.test.warning(t).map(|w| w.text()),
        "wave_peak": wave_peak,
        "seconds": s.test.input.time(),
        "out_level_db": s.test.output.level_db(),
        "out_hold_db": s.test.output.hold_db(),
        "out_wave_peak": out_peak,
        "round_trip_ms": s.test.round_trip().map(|r| (r.delay_s * 1000.0).round()),
        "fake": s.fake.kind.map(|k| format!("{k:?}")),
    });
    v.to_string()
}

/// The page's frame (see the module docs).
fn drive(world: &mut World) {
    let open = page_open(world) && world.contains_resource::<EchoTestState>();
    let host = world
        .get_resource::<EchoTestHost>()
        .copied()
        .unwrap_or_default();
    if !open {
        let (running, playing) = {
            let s = world.resource::<EchoTestState>();
            (s.running, s.playing)
        };
        if running {
            if playing {
                (host.stop_play)(world);
            }
            (host.stop)(world);
            let mut s = world.resource_mut::<EchoTestState>();
            s.running = false;
            s.playing = false;
            s.test = EchoTest::default();
            s.page = EchoPageInfo::default();
            world.resource_mut::<EchoServerLink>().want = false;
        }
        let mut scope = world.resource_mut::<EchoScope>();
        if scope.0.is_some() {
            scope.0 = None;
        }
        return;
    }
    let devices = (
        setting_text(world, "voice.input"),
        setting_text(world, "voice.output"),
    );
    let gate = et::clamp_gate(setting_int(world, "voice.gate_db", et::DEFAULT_GATE_DB)) as f32;
    let volume = setting_int(world, "voice.volume", 100).clamp(0, 200) as f32 / 100.0;
    let fake = world.resource::<EchoTestState>().fake.kind;
    let t = now(world, fake.is_some());
    // Opened now, or a device changed: (re)start.
    let restart = {
        let s = world.resource::<EchoTestState>();
        !s.running || s.devices != devices
    };
    if restart {
        // Whatever was open (another device, the real microphone before
        // a made-up one) closes first.
        (host.stop)(world);
        if fake.is_none() {
            (host.start)(world, devices.0.clone(), devices.1.clone());
        }
        let mut s = world.resource_mut::<EchoTestState>();
        s.running = true;
        s.devices = devices.clone();
        s.playing = false;
        s.test.set_gate_db(gate);
        s.test.start(t);
        s.fake.made = 0;
        s.fake.since = Some(t);
        s.fake.line.clear();
        world.resource_mut::<EchoServerLink>().want = false;
    }
    // The microphone (made up, or the app's).
    let cap = match fake {
        Some(kind) => {
            let mut s = world.resource_mut::<EchoTestState>();
            let rate = ocw_voice::mix::VOICE_RATE;
            let since = *s.fake.since.get_or_insert(t);
            let want = ((t - since).max(0.0) * f64::from(rate)) as u64;
            let n = want.saturating_sub(s.fake.made).min(u64::from(rate));
            let start = s.fake.made;
            let samples: Vec<f32> = (start..start + n).map(|i| kind.sample(i, rate)).collect();
            s.fake.made = start + n;
            EchoCapture {
                samples,
                rate,
                input: format!("made-up microphone ({kind:?})"),
                output: "default".into(),
                error: None,
                hint: None,
            }
        }
        None => (host.take)(world),
    };
    let link = world.resource::<EchoServerLink>().clone();
    let mut s = world.resource_mut::<EchoTestState>();
    s.test.set_gate_db(gate);
    if !cap.input.is_empty() {
        s.input = cap.input.clone();
    }
    if !cap.output.is_empty() {
        s.output = cap.output.clone();
    }
    if cap.rate > 0 && !cap.samples.is_empty() {
        s.rate = cap.rate;
    }
    s.error = cap.error.clone();
    s.hint = cap.hint.clone();
    s.test.push_input(&cap.samples, cap.rate, t);
    // The server test: the Echo bot's voice (or the simulated one).
    let server_state = if let Some(ms) = s.fake.echo_ms {
        let d = et::ENVELOPE_BIN_S.max(f64::from(ms) / 1000.0);
        let delay = (d * f64::from(cap.rate.max(1))) as usize;
        let mut back = Vec::with_capacity(cap.samples.len());
        for &x in &cap.samples {
            s.fake.line.push_back(x * 0.5);
            back.push(if s.fake.line.len() > delay {
                s.fake.line.pop_front().unwrap_or(0.0)
            } else {
                0.0
            });
        }
        s.test.push_returned(&back, cap.rate, t);
        ServerEcho::Ready
    } else {
        s.test.push_returned(&link.returned, link.rate, t);
        link.state.clone()
    };
    // A made-up microphone talks to the real Echo bot.
    let test_mic = (fake.is_some()
        && s.fake.echo_ms.is_none()
        && matches!(s.test.mode(), Mode::Server { .. }))
    .then(|| cap.samples.clone());
    s.test.tick(t);
    let to_play = s.test.take_play();
    let finished = s.playing && !s.test.playing();
    if to_play.is_some() {
        s.playing = true;
    } else if finished {
        s.playing = false;
    }
    s.page = EchoPageInfo {
        mode: match s.test.mode() {
            Mode::Live => EchoPageMode::Live,
            Mode::Recording { .. } => EchoPageMode::Recording,
            Mode::Playing { .. } => EchoPageMode::Playing,
            Mode::Server { .. } => EchoPageMode::Server,
        },
        server: server_state,
    };
    let view = scope_view(&s, volume, t);

    {
        let mut l = world.resource_mut::<EchoServerLink>();
        l.returned.clear();
        if let Some(m) = test_mic {
            l.test_mic.extend(m);
            let over = l
                .test_mic
                .len()
                .saturating_sub(ocw_voice::backend::MAX_TAP_SAMPLES);
            l.test_mic.drain(..over);
        }
    }
    if let Some(clip) = &to_play
        && fake.is_none()
    {
        (host.play)(world, clip, volume);
    }
    if finished && fake.is_none() {
        (host.stop_play)(world);
    }
    world
        .resource_mut::<EchoScope>()
        .set_if_neq(EchoScope(Some(view)));
}

fn db(x: f32) -> String {
    if x <= et::FLOOR_DB + 0.5 {
        "-inf".into()
    } else {
        format!("{x:.0}")
    }
}

fn scope_view(s: &EchoTestState, volume: f32, t: f64) -> EchoScopeView {
    let test = &s.test;
    let rate = if s.rate > 0 {
        format!(", {:.1} kHz", s.rate as f32 / 1000.0).replace(".0 kHz", " kHz")
    } else {
        String::new()
    };
    let device = if s.input.is_empty() {
        "opening".to_owned()
    } else {
        s.input.clone()
    };
    let lamp = |on: bool, text: &str| {
        if on {
            format!(" - {text}")
        } else {
            String::new()
        }
    };
    let input_label = format!(
        "Microphone: {device}{rate} - {} dBFS (peak {}){}{}",
        db(test.input.level_db()),
        db(test.input.hold_db()),
        lamp(test.input.clipping(), "CLIP"),
        lamp(test.speaking(), "speaking"),
    );
    let speaker = if s.output.is_empty() {
        "default".to_owned()
    } else {
        s.output.clone()
    };
    let vol = (volume * 100.0).round();
    let output_label = match test.mode() {
        Mode::Playing { .. } => format!(
            "Playback: {speaker}, volume {vol} % - {} dBFS (peak {})",
            db(test.output.level_db()),
            db(test.output.hold_db())
        ),
        Mode::Server { .. } => format!(
            "Echo bot (returned): {} dBFS (peak {}) - {}",
            db(test.output.level_db()),
            db(test.output.hold_db()),
            match test.round_trip() {
                Some(r) => format!("round trip {:.0} ms", r.delay_s * 1000.0),
                None => "round trip: speak to measure it".into(),
            }
        ),
        _ => format!(
            "Playback / echo: {speaker}, volume {vol} % (Record and play back, or Test via server)"
        ),
    };
    let meter = |m: &et::LevelMeter| ScopeMeter {
        level_db: m.level_db(),
        hold_db: m.hold_db(),
        clip: m.clipping(),
    };
    EchoScopeView {
        input: ScopeStrip {
            label: input_label,
            meter: meter(&test.input),
            wave: test.input_wave.columns(),
            speaking: Some(test.speaking()),
            progress: matches!(test.mode(), Mode::Recording { .. }).then(|| test.progress(t)),
        },
        output: ScopeStrip {
            label: output_label,
            meter: meter(&test.output),
            wave: test.output_wave.columns(),
            speaking: None,
            progress: matches!(test.mode(), Mode::Playing { .. }).then(|| test.progress(t)),
        },
        gate_db: test.gate.threshold_db,
    }
}

/// The page's status line (the menu view).
pub fn status(world: &World) -> String {
    let Some(s) = world.get_resource::<EchoTestState>() else {
        return String::new();
    };
    if let Some(e) = &s.error {
        return format!("No microphone: {e}");
    }
    if let Some(h) = &s.hint {
        return h.clone();
    }
    let t = now(world, s.fake.kind.is_some());
    if let Some(w) = s.test.warning(t) {
        return w.text().to_owned();
    }
    match s.test.mode() {
        Mode::Recording { .. } => format!(
            "Recording: speak now ({:.1} s of 5)",
            s.test.progress(t) * et::RECORD_S
        ),
        Mode::Playing { .. } => "Playing your recording back - listen".into(),
        Mode::Server { .. } if s.page.server == ServerEcho::Ready => {
            "Speak - the Echo bot sends it back through the server".into()
        }
        _ => "Speak - the bar should move into the green range".into(),
    }
}

/// The page's text: the server test's state, the round trip.
pub fn text(world: &World) -> Vec<String> {
    let Some(s) = world.get_resource::<EchoTestState>() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if s.fake.echo_ms.is_some() {
        out.push("Server test: a simulated Echo bot (voice.echo-test-fake --echo).".into());
    } else {
        out.push(s.page.server.text());
    }
    if s.page.mode == EchoPageMode::Server {
        out.push(match s.test.round_trip() {
            Some(r) => format!(
                "Round trip: {:.0} ms from your microphone to the speaker, the Echo bot's own wait included.",
                r.delay_s * 1000.0
            ),
            None => "Round trip: speak a few words to measure it.".into(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_made_up_signals_have_their_levels() {
        let rate = 48_000;
        let level = |k: Fake| {
            let s: Vec<f32> = (0..rate as u64 * 3).map(|i| k.sample(i, rate)).collect();
            let mut m = et::LevelMeter::new();
            let mut hold = et::FLOOR_DB;
            let mut clip = false;
            for c in s.chunks(480) {
                m.push(c, rate);
                hold = hold.max(m.rms_db());
                clip |= m.clipping();
            }
            (hold, clip)
        };
        let (tone, _) = level(Fake::Tone);
        assert!((tone + 18.0).abs() < 0.5, "{tone}");
        let (speech, clip) = level(Fake::Speech);
        assert!(et::zone(speech) == et::Zone::Green && !clip, "{speech}");
        assert!(level(Fake::Loud).1, "clips");
        let (quiet, _) = level(Fake::Quiet);
        assert!(
            quiet < et::GREEN_LOW_DB && quiet > et::SILENCE_DB,
            "{quiet}"
        );
        assert_eq!(level(Fake::Silence).0, et::FLOOR_DB);
    }
}
