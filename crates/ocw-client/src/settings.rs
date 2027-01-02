//! The settings registry (spec §3.2.1): typed variables with a key, type,
//! default, range or choices, description and scope, stored in
//! `settings.toml`. Bevy-free; the console commands `set` / `get` and the
//! menu pages read and write it through [`Settings`].
//!
//! Layers, lowest first: the registry default < `settings.toml` <
//! `autoexec.cfg` (it runs `set` commands like the console) < the command
//! line and `set --temp`. The last two only hold for the session and are
//! never saved.
//!
//! The file has one section per key prefix (`display.fps` is `fps` in
//! `[display]`). Keys the registry does not know are kept as they are and
//! written back; a value of the wrong type or out of range is reported and
//! the default used (the file entry stays until the setting is set again).
//!
//! Shared by both apps (spec §14 Phase 10 B5): the desktop keeps the text
//! in `settings.toml` ([`Settings::load`] / [`Settings::save`], native
//! only), the browser app the same text in the page's `localStorage`
//! ([`Settings::parse`] / [`Settings::to_toml`]); keys, defaults, ranges and
//! the apply commands are the same.

use std::collections::BTreeMap;

use ocw_render::navi_config;

use crate::bindings::PAD_CHOICES;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

/// The type of a setting and its allowed values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// `on` / `off` (also true / false, yes / no, 1 / 0).
    Bool,
    /// A whole number in `min..=max`; menus change it by `step`.
    Int { min: i64, max: i64, step: i64 },
    /// One of these words.
    Choice(&'static [&'static str]),
    /// Free text (a device name), at most [`MAX_TEXT_LEN`] characters.
    Text,
    /// A key binding (spec 3.2.5): one or two names of
    /// `bindings::KEY_CHOICES` separated by a comma ("Delete,Q"), or
    /// "none".
    Keys,
    /// The navi's screens in their order, `NAME:off` for one that is off
    /// (`ocw_render::navi_config::parse_screens`; spec 3.2 H3).
    NaviScreens,
    /// The fields of a navi screen: 1, 2, 4, 6 or 8 values
    /// (`ocw_render::navi_config::parse_fields`).
    NaviFields,
}

/// The choices of `trainer.wheel_mm`: the bike's, or a tyre's rolling
/// circumference in mm.
pub const WHEEL_CHOICES: [&str; 9] = [
    "bike", "2096", "2105", "2136", "2155", "2168", "2200", "2288", "2326",
];

/// The rider's wheel circumference of `trainer.wheel_mm` (`None`: the
/// bike's).
pub fn wheel_mm(value: &str) -> Option<u32> {
    value.trim().parse().ok().filter(|mm| *mm > 0)
}

/// Longest [`Kind::Text`] value.
pub const MAX_TEXT_LEN: usize = 200;

/// The file's section of the rider's choices for single other riders in
/// voice chat (spec §7.1.7 Q9): a volume and Block per rider key
/// (`ocw_voice::riders`), not registered settings:
///
/// ```toml
/// [voice_riders."name:ride.example.org/Bea Climber"]
/// name = "Bea Climber"
/// volume = 150
/// blocked = false
/// selected = true
/// ```
pub const VOICE_RIDERS: &str = "voice_riders";

/// Most riders remembered in [`VOICE_RIDERS`].
pub const MAX_VOICE_RIDERS: usize = 1000;

/// When a changed value takes effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// At once (the apply command runs on every change, and at the start).
    Live,
    /// At the next start of the app (`reset` / R restarts it).
    NextStart,
}

/// What the app does with a setting at the start (and, for
/// [`Scope::Live`], on every change).
#[derive(Debug, Clone, Copy)]
pub enum Apply {
    /// Run this console command line; `{}` is replaced with the value.
    Command(&'static str),
    /// The app reads it at the start: the command-line option of this name
    /// (`bots` for `--bots`), which overrides it for the session.
    Arg(&'static str),
    /// The app reads it at the start (no command-line option).
    App,
}

/// One registered setting.
#[derive(Debug, Clone, Copy)]
pub struct SettingDef {
    pub key: &'static str,
    pub kind: Kind,
    /// The default, written as in the console (`on`, `50`, `chase`).
    pub default: &'static str,
    pub description: &'static str,
    pub scope: Scope,
    pub apply: Apply,
}

/// A setting's value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Text(String),
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bool(b) => f.write_str(if *b { "on" } else { "off" }),
            Self::Int(i) => write!(f, "{i}"),
            Self::Text(s) => f.write_str(s),
        }
    }
}

impl Value {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn to_toml(&self) -> toml::Value {
        match self {
            Self::Bool(b) => toml::Value::Boolean(*b),
            Self::Int(i) => toml::Value::Integer(*i),
            Self::Text(s) => toml::Value::String(s.clone()),
        }
    }
}

/// Where a setting's current value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Default,
    File,
    /// `set --temp`: this session only.
    Temp,
    /// A command-line option: this session only.
    CommandLine,
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Default => "default",
            Self::File => "saved",
            Self::Temp => "temporary",
            Self::CommandLine => "command line",
        })
    }
}

/// A gamepad button binding (spec 3.2.1 M9, 3.2.5): one of the names of
/// `bindings::PAD_CHOICES`.
macro_rules! binding {
    ($key:literal, $default:literal, $choices:expr, $desc:literal) => {
        SettingDef {
            key: $key,
            kind: Kind::Choice($choices),
            default: $default,
            description: $desc,
            scope: Scope::Live,
            apply: Apply::App,
        }
    };
}

/// A key binding (spec 3.2.5): one or two key names of
/// `bindings::KEY_CHOICES`, comma separated ([`Kind::Keys`]).
macro_rules! keys_binding {
    ($key:literal, $default:literal, $desc:literal) => {
        SettingDef {
            key: $key,
            kind: Kind::Keys,
            default: $default,
            description: $desc,
            scope: Scope::Live,
            apply: Apply::App,
        }
    };
}

/// The fields of one of the navi's own screens (spec 3.2 H3).
macro_rules! navi_fields {
    ($key:literal, $screen:literal) => {
        SettingDef {
            key: $key,
            kind: Kind::NaviFields,
            default: "power_3s,heart_rate,cadence,time",
            description: concat!(
                "What the navi's own screen ",
                $screen,
                " shows (add it in the menu, or its name to display.navi_screens): the number of fields is the layout, the first is at the top left"
            ),
            scope: Scope::Live,
            apply: Apply::Command(concat!("hud.navi.fields ", $screen, " {}")),
        }
    };
}

/// All settings, in menu order (spec §3.2.1, Settings pages).
pub const SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "controls.autodrive",
        kind: Kind::Bool,
        default: "on",
        description: "Autodrive on at the start of a ride (A toggles it while riding)",
        scope: Scope::NextStart,
        apply: Apply::App,
    },
    SettingDef {
        key: "controls.invert_y",
        kind: Kind::Bool,
        default: "off",
        description: "Invert Y: moving the mouse or the right stick up looks down, for the ride's camera and the unicorn's look (spec §14 Phase 13B, 3.2.6 Q6)",
        scope: Scope::Live,
        apply: Apply::Command("god.invert {}"),
    },
    // The camera with the right stick (spec 3.2.6): read by
    // `ocw_ui::controls` every frame.
    SettingDef {
        key: "controls.camera_stick",
        kind: Kind::Choice(&["orbit", "off"]),
        default: "orbit",
        description: "The gamepad's right stick orbits the chase camera in a ride (LB + stick: zoom, R3: reset); off for a pad whose right stick drifts (the mouse, keys and touch still orbit) (spec 3.2.6)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "controls.camera_reset_after",
        kind: Kind::Choice(&["2s", "10s", "20s", "30s", "never"]),
        default: "never",
        description: "Reset camera view after: the chase camera eases back behind the rider - the direction and the zoom, over 0.6 - 1.0 s - this long after the last camera input of any device (mouse drag or wheel, touch, right stick, Shift + arrows, + / -); never: it stays where it was put until a reset (C, R3, middle click) (spec 3.2.6)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "controls.camera_sensitivity",
        kind: Kind::Int {
            min: 50,
            max: 200,
            step: 10,
        },
        default: "100",
        description: "Right-stick camera speed in percent (and Shift + arrows): 180 deg/s around the rider and 90 deg/s up / down at 100; also the workshop's, the unicorn's and the studio's stick (spec 3.2.6)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "controls.god_flight",
        kind: Kind::Choice(&["plane", "hover"]),
        default: "plane",
        description: "Unicorn mode: fly like a plane (always forward; arrows: throttle and bank) or hover (arrows: move, mouse: turn) (spec §14 Phase 13B)",
        scope: Scope::Live,
        apply: Apply::Command("god.flight {}"),
    },
    SettingDef {
        key: "controls.touchpad_look",
        kind: Kind::Choice(&["auto", "on", "off"]),
        default: "auto",
        description: "Unicorn mode: two fingers scrolling on a touchpad turn the view, pinching (or Ctrl + two fingers) changes the speed; auto (what looks like a touchpad; a mouse wheel changes the speed), on (every scrolling turns the view, for a touchpad taken for a wheel) or off (every scrolling changes the speed, for a wheel taken for a touchpad: some mice in a browser on a Mac, high-resolution wheels) (spec §14 Phase 13B)",
        scope: Scope::Live,
        apply: Apply::Command("god.touchpad {}"),
    },
    SettingDef {
        key: "controls.touchpad_reverse",
        kind: Kind::Bool,
        default: "off",
        description: "Unicorn mode: the touchpad's two-finger look the other way round, both ways; for a system with natural scrolling off (off: with natural scrolling the view follows the fingers as it follows the mouse) (spec §14 Phase 13B)",
        scope: Scope::Live,
        apply: Apply::Command("god.touchpad_reverse {}"),
    },
    // Touch mode (spec 3.2.2): read by `ocw_ui::touch` every frame.
    SettingDef {
        key: "controls.touch",
        kind: Kind::Choice(&["auto", "on", "off"]),
        default: "auto",
        description: "Touch mode: the menu's rows at least a finger high (48 px), lists paged earlier where the window is short; auto (on phones and tablets and after a touch, off again after a key, a click or a mouse move), on (always) or off (never) (spec 3.2.2)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    // Touch steering (spec §3.2.3): read by `ocw_ui::touch` every frame.
    SettingDef {
        key: "controls.touch_steer",
        kind: Kind::Choice(&crate::input::touch::TouchSetting::CHOICES),
        default: "auto",
        description: "Touch steering by the screen's left / right side: auto (hints on phones and tablets and after the first touch), on (always the hints) or off (no steering by touch) (spec §3.2.3)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "controls.touch_zones",
        kind: Kind::Choice(&["full", "lower"]),
        default: "full",
        description: "Touch steering zones: the full height below the top band, or only the lower half (spec §3.2.3)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "controls.touch_tip_seen",
        kind: Kind::Bool,
        default: "off",
        description: "The touch steering tip was shown on this device (set by the first touch steer)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "controls.touch_controls",
        kind: Kind::Choice(&["shown", "hidden"]),
        default: "shown",
        description: "The on-screen touch controls (the steering chevrons, the faster / slower marks, the tips): shown, or hidden – not drawn, but every touch area still works; the eye button beside the menu button switches it (spec §3.2.3)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "controls.touch_hand",
        kind: Kind::Choice(&["right", "left"]),
        default: "right",
        description: "The hand the on-screen touch buttons are for: right (the menu and hide buttons at the top left, clear of the right thumb) or left (mirrored to the top right); the steering sides never swap – the left side always steers left (spec 3.2.3)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "controls.haptics",
        kind: Kind::Bool,
        default: "on",
        description: "A short vibration on a touch step (10 ms: a steering tap, a faster / slower step, an exit tapped on the junction fan) and when the junction's choice locks (20 ms); only where the browser can vibrate (Chrome and Firefox on Android) – iOS and the desktop app have none (spec 3.2.3)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "controls.touch_hidden_hint_seen",
        kind: Kind::Bool,
        default: "off",
        description: "The hint \"Controls hidden – they still work\" was shown on this device (set when the touch controls are hidden the first time)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "trainer.difficulty",
        kind: Kind::Int {
            min: 0,
            max: 100,
            step: 5,
        },
        default: "50",
        description: "Trainer difficulty in percent: how much of the road gradient SIM mode sends",
        scope: Scope::Live,
        apply: Apply::Command("trainer.difficulty {}"),
    },
    SettingDef {
        key: "trainer.wheel_mm",
        kind: Kind::Choice(&WHEEL_CHOICES),
        default: "bike",
        description: "The wheel's circumference (mm) for a speed sensor's speed: bike (from the bike: road 2105, gravel 2200, MTB 2288), or 2096 (700x23C), 2105 (700x25C), 2136 (700x28C), 2155 (700x32C), 2168 (700x35C), 2200 (700x40C), 2288 (29x2.25), 2326 (29x2.4) (spec 14 Phase 17)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "trainer.virtual_power",
        kind: Kind::Int {
            min: 0,
            max: 2000,
            step: 10,
        },
        default: "200",
        description: "Power of the virtual trainer at the start, in watts",
        scope: Scope::NextStart,
        apply: Apply::Arg("power"),
    },
    // A steering plate (spec 3.4.3, the Elite Sterzo Smart): read by
    // `ocw_ui::steering` whenever the settings change.
    SettingDef {
        key: crate::steering::SETTING_SENSITIVITY,
        kind: Kind::Int {
            min: crate::steering::SENSITIVITY_MIN,
            max: crate::steering::SENSITIVITY_MAX,
            step: 10,
        },
        default: "100",
        description: "Steering plate sensitivity in percent (50-200): 100 = realistic, the bar angle is the front wheel's; more turns tighter for the same bar angle (spec 3.4.3)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: crate::steering::SETTING_DEAD_ZONE,
        kind: Kind::Choice(&crate::steering::DEAD_ZONE_CHOICES),
        default: "2.5",
        description: "Steering plate dead zone in degrees (0-6 in 0.5 steps): bar angles this close to the centre steer straight; beyond it the steering rises smoothly from zero (spec 3.4.3)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: crate::steering::SETTING_INVERT,
        kind: Kind::Bool,
        default: "off",
        description: "Invert the steering plate: turning the bars left steers right (spec 3.4.3)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: crate::steering::SETTING_CALIBRATIONS,
        kind: Kind::Text,
        default: "none",
        description: "Steering plate calibrations, written by Devices -> Steering -> Calibrate (steer.calibrate): SERIAL=centre/full left/full right in degrees per plate, separated by ';', or none (spec 3.4.3)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    // A debug aid (spec 5.2.1 *Steering debug log*): no menu row, the
    // config file and the console (`steering.log on|off|status`).
    SettingDef {
        key: crate::steering_log::SETTING,
        kind: Kind::Bool,
        default: "off",
        description: "Debug: write the steering debug log - one JSON line per frame (at most 50 a second) with the steering source, the steering plate's raw and corrected angles, the intent sent and the rider as predicted and as confirmed by the server, plus junction, link and device events - to <data dir>/ocw/logs/steering-YYYYMMDD-HHMMSS.jsonl (50 MB a file, the last 5 kept; spec 5.2.1; console steering.log on|off|status for this session)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "display.hud",
        kind: Kind::Bool,
        default: "on",
        description: "Show the HUD (power, speed, route, keys)",
        scope: Scope::Live,
        apply: Apply::Command("hud {}"),
    },
    SettingDef {
        key: "display.units",
        kind: Kind::Choice(&["metric", "imperial"]),
        default: "metric",
        description: "Units of speed and distance in the HUD (km/h and km, or mph and mi)",
        scope: Scope::Live,
        apply: Apply::Command("hud.units {}"),
    },
    SettingDef {
        key: "display.map",
        kind: Kind::Bool,
        default: "on",
        description: "Show the navi in the HUD (bottom right: a bike computer with several screens, display.navi_screens; N cycles them and hides the navi after the last)",
        scope: Scope::Live,
        apply: Apply::Command("hud.map {}"),
    },
    SettingDef {
        key: "display.navi_auto",
        kind: Kind::Choice(&["off", "crashes", "climbs", "both"]),
        default: "both",
        description: "When the navi switches its screen by itself while it is shown: off, crashes (Status for 5 s after a crash or a hit with damage on), climbs (Climb from the start of a climb of at least 500 m and 3 % to its top) or both; N ends it",
        scope: Scope::Live,
        apply: Apply::Command("hud.navi.auto {}"),
    },
    // Spec 3.2 H3: the navi's screens and their fields, also for the VR
    // bike computer (H4).
    SettingDef {
        key: "display.navi_screens",
        kind: Kind::NaviScreens,
        default: "map,ride,climb,totals,status",
        description: "The navi's screens in the order N goes through them, with commas; NAME:off leaves a screen out (it does not show by itself either), own1 to own8 are your own screens; at least one stays on",
        scope: Scope::Live,
        apply: Apply::Command("hud.navi.screens {}"),
    },
    SettingDef {
        key: "display.navi_ride",
        kind: Kind::NaviFields,
        default: "speed,power,cadence,heart_rate,gradient,time",
        description: "What the navi's Ride screen shows: the number of fields is the layout, the first is at the top left",
        scope: Scope::Live,
        apply: Apply::Command("hud.navi.fields ride {}"),
    },
    SettingDef {
        key: "display.navi_totals",
        kind: Kind::NaviFields,
        default: "distance,climbed,speed_avg,power_avg,energy,clock",
        description: "What the navi's Totals screen shows: the number of fields is the layout, the first is at the top left",
        scope: Scope::Live,
        apply: Apply::Command("hud.navi.fields totals {}"),
    },
    navi_fields!("display.navi_own1", "own1"),
    navi_fields!("display.navi_own2", "own2"),
    navi_fields!("display.navi_own3", "own3"),
    navi_fields!("display.navi_own4", "own4"),
    navi_fields!("display.navi_own5", "own5"),
    navi_fields!("display.navi_own6", "own6"),
    navi_fields!("display.navi_own7", "own7"),
    navi_fields!("display.navi_own8", "own8"),
    SettingDef {
        key: "display.navi_max_heart_rate",
        kind: Kind::Int {
            min: 120,
            max: 220,
            step: 1,
        },
        default: "190",
        description: "Your maximum heart rate in bpm: the navi's heart rate zone field shows zone 1 below 60 % of it, 2 below 70 %, 3 below 80 %, 4 below 90 %, 5 above",
        scope: Scope::Live,
        apply: Apply::Command("hud.navi.max_hr {}"),
    },
    SettingDef {
        key: "display.map_zoom",
        kind: Kind::Choice(&["auto", "1", "2", "3", "4", "5", "6", "7"]),
        default: "auto",
        description: "The navigation map's zoom: auto (by speed, closer at junctions) or 1 (closest) - 7",
        scope: Scope::Live,
        apply: Apply::Command("hud.map.zoom {}"),
    },
    SettingDef {
        key: "display.gps",
        kind: Kind::Bool,
        default: "on",
        description: "Show the GPS line in the HUD (bottom left: latitude, longitude, altitude; rides on real maps and route files; a phone's small HUD has no room for it)",
        scope: Scope::Live,
        apply: Apply::Command("hud.gps {}"),
    },
    // Spec 3.2 *The status line* (H1): the debug lines that left the top
    // of the HUD.
    SettingDef {
        key: "display.hud_details",
        kind: Kind::Bool,
        default: "off",
        description: "Debug: show the HUD details - a grid ride's road blocks under the status line, the timestamp at the top right and, on a phone, the GPS line (spec 3.2; console hud.details on|off)",
        scope: Scope::Live,
        apply: Apply::Command("hud.details {}"),
    },
    SettingDef {
        key: "display.photo_preview",
        kind: Kind::Bool,
        default: "on",
        description: "Show a photo just saved (screenshot, ride photographer) for 3 seconds in the HUD (top right)",
        scope: Scope::Live,
        apply: Apply::Command("hud.photo_preview {}"),
    },
    // The line for a planned ride the rider subscribed to (spec 3.2.8).
    SettingDef {
        key: "display.ride_messages",
        kind: Kind::Bool,
        default: "on",
        description: "Say with a line, a Join button and a soft tone when the room of a planned ride you subscribed to opens, anywhere in the app, also during another ride (off: no line, no tone, and the server is not asked about it)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "display.voice_hud",
        kind: Kind::Choice(&["off", "compact", "full"]),
        default: "compact",
        description: "Voice status in the HUD (top right): compact (a row of icons - my microphone, I hear, the riders - only while in a call), full (the rows: the call, my microphone, whom I hear, who speaks) or off",
        scope: Scope::Live,
        apply: Apply::Command("hud.voice {}"),
    },
    SettingDef {
        key: "display.fps",
        kind: Kind::Bool,
        default: "off",
        description: "Show the FPS counter",
        scope: Scope::Live,
        apply: Apply::Command("fps {}"),
    },
    // A debug aid for multiplayer (spec 6.2.1 N12): no menu row, the
    // config file and the console (`net.overlay on|off`).
    SettingDef {
        key: "display.net_overlay",
        kind: Kind::Bool,
        default: "off",
        description: "Debug: show the network overlay under the FPS counter (top right) - round trip, jitter, snapshot loss and age, the others' playback delay, guessing, jumps and stops, the own rider's corrections and snaps, the inputs the server applied and missed (spec 6.2.1 N12; console net.overlay on|off)",
        scope: Scope::Live,
        apply: Apply::Command("net.overlay {}"),
    },
    // Spec 11.4.2 Q6 (c): an optional performance graph (off), Settings
    // → Display → Performance, console `perf graph on|off`.
    SettingDef {
        key: "display.perf_graph",
        kind: Kind::Bool,
        default: "off",
        description: "Show the performance graph under the FPS counter (top right): the last 120 frame times as bars (green within the target, yellow slower, red a hitch) with p50, p99, 1 % low and hitches a minute (spec 11.4.2 Q6; console perf graph on|off)",
        scope: Scope::Live,
        apply: Apply::Command("perf graph {}"),
    },
    SettingDef {
        key: "display.camera",
        kind: Kind::Choice(&["chase", "side", "top"]),
        default: "chase",
        description: "Camera perspective",
        scope: Scope::Live,
        apply: Apply::Command("camera.mode {}"),
    },
    SettingDef {
        key: "display.quality",
        kind: Kind::Choice(crate::quality::QualitySetting::CHOICES),
        default: "auto",
        description: "Graphics quality: shadows, MSAA, view distance, trees, houses, particles; auto = by GPU and device (High on the desktop and WebGPU, Low on WebGL 2 and in the light version of phones and tablets; spec §14 Phase 10 B7)",
        scope: Scope::Live,
        apply: Apply::Command("quality {}"),
    },
    // The game's colours (spec 11.4.5 *Vivid color mode*).
    SettingDef {
        key: "display.vivid_color_mode",
        kind: Kind::Int {
            min: 0,
            max: 100,
            step: 10,
        },
        default: "100",
        description: "Vivid color mode: how strong the colours of the ride are in %, 0 - 100 (0 = the plain colours, exactly as before there was this setting; 100 = the whole look: deeper blacks, richer greens and skies)",
        scope: Scope::Live,
        apply: Apply::Command("look.vivid {}"),
    },
    // The render distance (spec §14 Phase 10, 10G; `view_distance`).
    SettingDef {
        key: "display.view_distance",
        kind: Kind::Choice(crate::view_distance::DISTANCE_CHOICES),
        default: "preset",
        description: "Render distance in km (1 – 10, 12, 15, 20, 25, 30, 40, 50, 60, 80, 100, 120, 150, 200, 250, 300, 400) or unlimited (= 400 km); preset = the quality preset's (High unlimited, Medium 30, Low 8). The upper limit of the dynamic mode; the far view's data are fetched this far. Another number is taken as the nearest step",
        scope: Scope::Live,
        apply: Apply::Command("view {}"),
    },
    SettingDef {
        key: "display.view_distance_auto",
        kind: Kind::Bool,
        default: "on",
        description: "Adjust the render distance to the frame rate: shorter below the target, longer when there is room (up to display.view_distance)",
        scope: Scope::Live,
        apply: Apply::Command("view auto {}"),
    },
    SettingDef {
        key: "display.target_fps",
        kind: Kind::Choice(crate::view_distance::TARGET_CHOICES),
        default: "auto",
        description: "Target frame rate of the dynamic render distance: auto = the display's refresh on the desktop, 60 in the browser; display, or a rate",
        scope: Scope::Live,
        apply: Apply::Command("view target {}"),
    },
    SettingDef {
        key: "display.night_brightness",
        kind: Kind::Int {
            min: 0,
            max: 50,
            step: 5,
        },
        default: "10",
        description: "Least light at night in % of daylight (0 = realistic darkness; spec §14 Phase 9)",
        scope: Scope::Live,
        apply: Apply::Command("sky.night {}"),
    },
    SettingDef {
        key: "display.sky",
        kind: Kind::Choice(&["atmosphere", "simple"]),
        default: "atmosphere",
        description: "Atmosphere: physically based haze over the land and sunlight, or simple (for weak GPUs); the sky itself is the same",
        scope: Scope::Live,
        apply: Apply::Command("sky.mode {}"),
    },
    SettingDef {
        key: "display.bike_lights",
        kind: Kind::Choice(&["auto", "on", "off"]),
        default: "auto",
        description: "Bike lights of all riders: from dusk to dawn (auto), always or never",
        scope: Scope::Live,
        apply: Apply::Command("sky.lights {}"),
    },
    SettingDef {
        key: "display.orthophoto",
        kind: Kind::Bool,
        default: "on",
        description: "Ground: the real place's orthophoto near the roads, where the world package has it (spec §14 Phase 8 T7)",
        scope: Scope::Live,
        apply: Apply::Command("ortho {}"),
    },
    // Spec 4.6.2 Q1: the ground detail beside and on the roads.
    SettingDef {
        key: "display.ground_detail",
        kind: Kind::Choice(&["auto", "off", "low", "full"]),
        default: "auto",
        description: "World: stones, dirt, tufts, leaves and plant bits beside and on the roads; auto = by the quality preset (High all to 80 m, Medium 60 % to 55 m, Low 25 % to 35 m), low = 25 % to 35 m, full = all to 80 m (spec 4.6.2)",
        scope: Scope::Live,
        apply: Apply::Command("ground_detail {}"),
    },
    SettingDef {
        key: "display.road_barriers",
        kind: Kind::Bool,
        default: "off",
        description: "World: gates, bollards and barriers on the roads (never solid on the road; spec §14 Phase 12 Q7)",
        scope: Scope::Live,
        apply: Apply::Command("road_barriers {}"),
    },
    SettingDef {
        key: "display.unicorn_trail",
        kind: Kind::Bool,
        default: "on",
        description: "Effects: the rainbow trail behind the unicorns of unicorn mode",
        scope: Scope::Live,
        apply: Apply::Command("god.trail {}"),
    },
    SettingDef {
        key: "display.fullscreen",
        kind: Kind::Bool,
        default: "off",
        description: "Borderless fullscreen on the current monitor (F11 toggles it while riding)",
        scope: Scope::NextStart,
        apply: Apply::Arg("fullscreen"),
    },
    // VR (spec §14 Phase 11, X1): the headset as a viewing device of the
    // desktop app (the `vr` build; `--vr` for one session).
    SettingDef {
        key: "vr.enabled",
        kind: Kind::Bool,
        default: "off",
        description: "Ride in a VR headset over OpenXR (Oculus Link, SteamVR, Monado); without a headset the app runs as before (desktop app built with VR)",
        scope: Scope::NextStart,
        apply: Apply::Arg("vr"),
    },
    // Which OpenXR runtime the start uses (11E Q18 (b),
    // `ocw_xr::runtime`): set for the app's process only.
    SettingDef {
        key: "vr.runtime",
        kind: Kind::Text,
        default: "system",
        description: "The OpenXR runtime VR starts with: system = the one set active on this computer, wivrn = WiVRn for a Meta Quest from Linux (make deps-vr-wivrn), monado = Monado (both Linux only), or the path of a runtime manifest (openxr_*.json); only for this app, never changes the active runtime; XR_RUNTIME_JSON in the environment wins; read at the start",
        scope: Scope::NextStart,
        apply: Apply::Arg("vr_runtime"),
    },
    SettingDef {
        key: "vr.mirror",
        kind: Kind::Choice(&["eye", "both", "chase"]),
        default: "eye",
        description: "What the monitor shows in VR: one eye, both eyes side by side, or the chase camera (for spectators; costs a third view)",
        scope: Scope::Live,
        apply: Apply::Command("vr mirror {}"),
    },
    // The bike computer on the bar (spec §14 Phase 11, v4.68): its size
    // (times the real one, %; readable on the Quest 1 from 275 %) and the
    // tilt added to its aim at the eyes.
    SettingDef {
        key: "vr.computer_size",
        kind: Kind::Int {
            min: 100,
            max: 400,
            step: 25,
        },
        default: "275",
        description: "VR: the bike computer's size on the bar, % of a real one (larger reads better in the headset)",
        scope: Scope::Live,
        apply: Apply::Command("vr computer size {}"),
    },
    SettingDef {
        key: "vr.computer_tilt",
        kind: Kind::Int {
            min: -30,
            max: 30,
            step: 5,
        },
        default: "0",
        description: "VR: the bike computer's screen tilted toward you (+) or flatter (−), degrees from facing your eyes",
        scope: Scope::Live,
        apply: Apply::Command("vr computer tilt {}"),
    },
    // The ride photographer (spec §2.11).
    SettingDef {
        key: "photographer.enabled",
        kind: Kind::Bool,
        default: "on",
        description: "The ride photographer: a person or a drone takes up to 5 photos of nice views per ride",
        scope: Scope::Live,
        apply: Apply::Command("photographer {}"),
    },
    // The other riders' photographers (spec 2.11 Q5, decided 2026-11-19):
    // shown or hidden here only – the own photographer, the server and the
    // other riders are not affected.
    SettingDef {
        key: "photographer.others",
        kind: Kind::Bool,
        default: "on",
        description: "The other riders' photographers: their person, drone and flash and the shutter and drone sounds (off: hidden for you only)",
        scope: Scope::Live,
        apply: Apply::Command("photographer others {}"),
    },
    // The one folder for everything OCW saves for the user (spec 3.2.4a,
    // v9.04): Activities (a folder per ride with its FIT and media/),
    // Routes, Workouts, Profiles, Studio, config. It replaces
    // `activities.folder` (v4.85 – v9.03). The app finds the folder before
    // it reads this file through the pointer file `location` in the
    // system's config folder (or `OCW_HOME`); a value here that names
    // another folder asks whether to move the data there.
    SettingDef {
        key: "files.home",
        kind: Kind::Text,
        default: "default",
        description: "The OCW folder, where everything OCW saves for you is (Activities, Routes, Workouts, Profiles, Studio, config): default = ~/OCW (Windows %USERPROFILE%\\OCW), or a path (~/ for the home folder); changing it asks whether to move your data there",
        scope: Scope::Live,
        apply: Apply::Command("files.home \"{}\""),
    },
    // Strava (spec 2.8.1 Q6, v5.05): only the Strava recordings (S … S)
    // go to Strava, never whole rides; on: they are uploaded automatically
    // once the API app is set up and the account linked, off: they wait
    // for the upload by hand (the ride page's *Upload now*, or in the
    // browser). The desktop keeps it as the one `[strava] auto_upload` of
    // `ocw.toml` (spec 3.2.4; `config::SettingsStore`).
    SettingDef {
        key: "strava.auto_upload",
        kind: Kind::Bool,
        default: "on",
        description: "Upload the Strava recordings (S … S) to Strava automatically (your API app, account linked); off: they wait for you to upload them from the ride's page. Whole rides never go to Strava",
        scope: Scope::Live,
        apply: Apply::Command("strava.auto_upload {}"),
    },
    // Ride → Host a ride (spec §7.1.7 Q4): the router's ports opened by
    // UPnP while hosting; read at *Start hosting*, switched on the wizard's
    // Options page (`host.plan upnp`). The headless server has `--upnp`
    // (off by default).
    // Which server `default` means for the two below (spec 11.6.1): the
    // public one or the test server beside it; read at the start.
    SettingDef {
        key: "net.server",
        kind: Kind::Choice(&["production", "testing"]),
        default: "production",
        description: "Which server the defaults of net.public_server and account.server name (spec 11.6.1): production = the public server ocw.newk.it, testing = the test server ocw-test.newk.it (ride server and sign-in together); an explicit URL or --join / --account-server still wins; read at the start",
        scope: Scope::NextStart,
        apply: Apply::App,
    },
    SettingDef {
        key: "net.public_server",
        kind: Kind::Text,
        default: "default",
        description: "The public server Ride -> Join and the start offer first (spec 11.5, 11.6 Q1): default = the deploy server ocw.newk.it (https://ocw.newk.it/join.json), off = none, or another join info URL (https://.../join.json)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    // Settings → Account (spec 9.1, 9.2 H3): the accounts server the
    // sign-in uses; `--account-server` / OCW_ACCOUNT_SERVER win over it.
    SettingDef {
        key: "account.server",
        kind: Kind::Text,
        default: "default",
        description: "The accounts server for Settings -> Account (spec 9.2 H3): default = the public one on the deploy server (https://ocw.newk.it/id), off = no sign-in (riding anonymously), or another accounts server URL (https://...); read at the start",
        scope: Scope::NextStart,
        apply: Apply::App,
    },
    SettingDef {
        key: "host.upnp",
        kind: Kind::Bool,
        default: "on",
        description: "Host a ride: open the router's ports automatically (UPnP) while hosting, removed after",
        scope: Scope::Live,
        apply: Apply::App,
    },
    // Ride → Host a ride (spec §7.1.7 Q15): voice chat on the hosted
    // ride – the bundled voice server starts with it; read at *Start
    // hosting*, switched on the wizard's Options page (`host.plan voice`).
    // The headless server has `--voice off`.
    SettingDef {
        key: "host.voice",
        kind: Kind::Bool,
        default: "on",
        description: "Host a ride: voice chat on the hosted ride (off: no voice server, the riders have no voice on it)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "ride.bots",
        kind: Kind::Int {
            min: 0,
            max: 50,
            step: 1,
        },
        default: "10",
        description: "Number of test riders (bots) on the local server",
        scope: Scope::NextStart,
        apply: Apply::Arg("bots"),
    },
    // The bots' average power (decision 2026-12-13; spec 14 Phase 12
    // *Bots' power range*): read when a session starts (R restarts); a
    // minimum above the maximum is swapped.
    SettingDef {
        key: "bots.power_min",
        kind: Kind::Int {
            min: 0,
            max: 1500,
            step: 10,
        },
        default: "50",
        description: "Bots: the lowest average power of a bot (W); a minimum above the maximum is swapped with it",
        scope: Scope::NextStart,
        apply: Apply::App,
    },
    SettingDef {
        key: "bots.power_max",
        kind: Kind::Int {
            min: 0,
            max: 1500,
            step: 10,
        },
        default: "400",
        description: "Bots: the highest average power of a bot (W)",
        scope: Scope::NextStart,
        apply: Apply::App,
    },
    SettingDef {
        key: "bots.power_spread",
        kind: Kind::Choice(&["random", "even"]),
        default: "random",
        description: "Bots: how their average powers lie in the range: random (each bot drawn at random, the same every ride) or even (spread evenly from lowest to highest)",
        scope: Scope::NextStart,
        apply: Apply::App,
    },
    SettingDef {
        key: "ride.random_start",
        kind: Kind::Bool,
        default: "on",
        description: "Start at a random point of the route or the road graph",
        scope: Scope::NextStart,
        apply: Apply::Arg("random_start"),
    },
    // Each rider's own, on every server (spec 2.2.1 *Off the roundabout*,
    // Q2): the values are `ocw_world::network::ring::RingExit`'s ids.
    SettingDef {
        key: "ride.roundabout_exit",
        kind: Kind::Choice(&["straight", "main_road", "first", "random"]),
        default: "straight",
        description: "Roundabout exit when you press nothing (free ride): straight (straight on: your road, else straight across), main_road (the biggest road up to 45 degrees beside straight on, your own road too if it turns off further), first (the first exit) or random (another exit each time); an exit you choose and a route come first",
        scope: Scope::Live,
        apply: Apply::Command("ride.roundabout_exit {}"),
    },
    // Collisions (spec §14 Phase 12A, Q1 / Q3, 12D): the session's rules
    // (the host decides in shared rides) and an aid for manual steering.
    SettingDef {
        key: "ride.collisions",
        kind: Kind::Bool,
        default: "on",
        description: "Rider collisions: soft bumps and crashes (group rides: soft bumps only; in shared rides the host decides)",
        scope: Scope::Live,
        apply: Apply::Command("ride.collisions {}"),
    },
    SettingDef {
        key: "ride.chaotic_bots",
        kind: Kind::Bool,
        default: "off",
        description: "Bots sometimes make mistakes (late reactions, wheel touches) that can cause crashes",
        scope: Scope::Live,
        apply: Apply::Command("ride.chaotic_bots {}"),
    },
    // Damage (spec §14 Phase 12A, 12E, Q1: off by default; Q6: it carries
    // over between rides, repairs in the workshop).
    SettingDef {
        key: "ride.damage",
        kind: Kind::Bool,
        default: "off",
        description: "Damage: hits hurt the rider and damage the bike (only with collisions on; it carries over to the next ride, repairs in the workshop); while damage can happen (damage and collisions on), the HUD shows the bike's parts and the rider's condition with their effects",
        scope: Scope::Live,
        apply: Apply::Command("ride.damage {}"),
    },
    SettingDef {
        key: "ride.proximity_cue",
        kind: Kind::Bool,
        default: "off",
        description: "A soft sound and a HUD arrow when someone is close beside (1 m), in front or behind (2 m); it never steers",
        scope: Scope::Live,
        apply: Apply::Command("ride.proximity_cue {}"),
    },
    // Spec §14 Phase 12D: the "last moment" warning (an aid that never
    // steers; on by default, proposal v3.22).
    SettingDef {
        key: "ride.hit_warning",
        kind: Kind::Bool,
        default: "on",
        description: "An amber warning about a second before a predicted hit, and when the tyres slide on a wet road; it never steers",
        scope: Scope::Live,
        apply: Apply::Command("ride.hit_warning {}"),
    },
    // Spec §14 Phase 12C: the chase camera shakes after a crash or a hard
    // bump (off for motion comfort; the kiosk's show mode turns it off).
    SettingDef {
        key: "display.camera_shake",
        kind: Kind::Bool,
        default: "on",
        description: "The camera shakes briefly after a crash or a hard bump (turn off for motion comfort)",
        scope: Scope::Live,
        apply: Apply::Command("camera.shake {}"),
    },
    // The organiser's rules for the events this rider starts (spec §14
    // Phase 12 K6; the Organiser rules page, read by `event …` when its
    // option is not given): `auto` = the default by the event's kind.
    SettingDef {
        key: "event.collisions",
        kind: Kind::Choice(&["auto", "off", "soft", "full"]),
        default: "auto",
        description: "Collisions in the events you start: auto (group rides soft bumps, races the full model), off, soft (bumps only), full",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "event.damage",
        kind: Kind::Choice(&["auto", "on", "off"]),
        default: "auto",
        description: "Damage in the events you start: auto (your ride.damage), on, off",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "event.aids",
        kind: Kind::Choice(&["auto", "on", "off"]),
        default: "auto",
        description: "Riding aids (the last-moment warning, the proximity arrow and bell) allowed in the events you start: auto (allowed, races too), on, off",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "event.allow_wild",
        kind: Kind::Bool,
        default: "off",
        description: "Allow wild mode in events you host, including the start pen (off by default)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "event.chaotic_bots",
        kind: Kind::Choice(&["auto", "on", "off"]),
        default: "auto",
        description: "Chaotic bots in the events you start: auto (your ride.chaotic_bots), on, off",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "event.neutral_service",
        kind: Kind::Bool,
        default: "off",
        description: "Neutral service in the events you start: a spare bike for a broken one (else DNF), a 30 s stop restores the bike",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "event.dnf_injured",
        kind: Kind::Bool,
        default: "off",
        description: "In the events you start a badly injured rider is DNF",
        scope: Scope::Live,
        apply: Apply::App,
    },
    // Real weather (spec §14 Phase 9, S7): the weather machine's Real
    // weather page saves them (`weather.real`, `weather.provider`).
    SettingDef {
        key: "weather.real",
        kind: Kind::Bool,
        default: "on",
        description: "Rides start in real weather from the providers (local rides; not in screenshot or capture runs unless --real-weather true)",
        scope: Scope::NextStart,
        apply: Apply::App,
    },
    // Weather physics (spec §14 Phase 9, S6, Q4): the local rides' switch;
    // in a shared ride the host's, in an event the organiser's applies.
    SettingDef {
        key: "weather.physics",
        kind: Kind::Bool,
        default: "on",
        description: "The weather affects the physics: wind, air density, wet roads; the trainer gets the wind (in shared rides the host decides, in events the organizer)",
        scope: Scope::Live,
        apply: Apply::Command("weather.physics {}"),
    },
    SettingDef {
        key: "weather.provider",
        kind: Kind::Choice(&["automatic", "meteoswiss", "dwd", "metno", "open-meteo"]),
        default: "automatic",
        description: "Data source of real weather: automatic (MeteoSwiss, DWD, then MET Norway), or one provider",
        scope: Scope::Live,
        apply: Apply::Command("weather.provider {}"),
    },
    // Traffic (spec 14 Phase 18, 18A; Q1: aircraft on, road traffic and
    // UFOs off on a first start). Road traffic is the session's (the host
    // decides in shared rides, the organiser in events, Q2) and only in
    // the desktop app (Q9); aircraft and UFOs are the rider's own view.
    SettingDef {
        key: "traffic.enabled",
        kind: Kind::Bool,
        default: "on",
        description: "Traffic: the master switch; off = empty roads and sky (in shared rides the host's road traffic stays: it can touch you)",
        scope: Scope::Live,
        apply: Apply::Command("traffic enabled {}"),
    },
    SettingDef {
        key: "traffic.road",
        kind: Kind::Choice(&["off", "light", "normal", "busy", "lunatic"]),
        default: "off",
        description: "Road traffic: cars, vans, lorries, buses, motorbikes, tractors; normal follows the time of day, light a quarter, busy 1.5 x; lunatic: drivers speed and overtake dangerously (in shared rides the host decides, in events the organiser; desktop only)",
        scope: Scope::Live,
        apply: Apply::Command("traffic road {}"),
    },
    SettingDef {
        key: "traffic.manners",
        kind: Kind::Choice(&["polite", "mostly_polite", "some_realism"]),
        default: "polite",
        description: "Driver manners: polite (legal distance, no horns), mostly_polite (an occasional honk at a rider in the middle of the road), some_realism (now and then a close pass that never touches); the host decides in shared rides",
        scope: Scope::Live,
        apply: Apply::Command("traffic manners {}"),
    },
    SettingDef {
        key: "traffic.air",
        kind: Kind::Choice(&["off", "simulated", "live"]),
        default: "simulated",
        description: "Aircraft: airliners, small planes, helicopters, gliders, balloons; simulated, or live positions where a feed is reachable (until then simulated); for you only",
        scope: Scope::Live,
        apply: Apply::Command("traffic air {}"),
    },
    SettingDef {
        key: "traffic.ufo",
        kind: Kind::Choice(&["off", "rare", "often"]),
        default: "off",
        description: "UFOs: rare (now and then on clear nights), often (also by day high in the sky); they play with the unicorn, never touch a rider, never in events; for you only",
        scope: Scope::Live,
        apply: Apply::Command("traffic ufo {}"),
    },
    SettingDef {
        key: "traffic.sound",
        kind: Kind::Bool,
        default: "on",
        description: "Sounds of vehicles and aircraft",
        scope: Scope::Live,
        apply: Apply::Command("traffic sound {}"),
    },
    SettingDef {
        key: "traffic.live_road",
        kind: Kind::Bool,
        default: "off",
        description: "Live traffic data: live road events or density where the world has a suitable source (Tenerife: closures, roadworks and reported jams of the DGT; elsewhere the traffic follows the statistics)",
        scope: Scope::Live,
        apply: Apply::Command("traffic live_road {}"),
    },
    // Every ride records (spec 3.2.4a, v9.07: the switch `ride.record` is
    // gone); a ride under both limits is not kept – 0 keeps every ride.
    SettingDef {
        key: "activities.min_duration",
        kind: Kind::Int {
            min: 0,
            max: 120,
            step: 1,
        },
        default: "5",
        description: "Short rides are not saved: a ride shorter than this many minutes and than activities.min_distance is deleted at its end; minutes, 0 keeps every ride",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "activities.min_distance",
        kind: Kind::Int {
            min: 0,
            max: 100_000,
            step: 500,
        },
        default: "1000",
        description: "Short rides are not saved: a ride shorter than this many metres and than activities.min_duration is deleted at its end; metres (1000 = 1 km), 0 keeps every ride",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "recording.gpx",
        kind: Kind::Bool,
        default: "on",
        description: "Every saved ride also gets a GPX file next to its FIT file (same name, .gpx; the virtual track with time, elevation, power, heart rate and cadence; also in the browser's downloads); off writes the FIT file only",
        scope: Scope::Live,
        apply: Apply::App,
    },
    // Audio (spec §3.3): volumes in percent, master × bus.
    SettingDef {
        key: "audio.master",
        kind: Kind::Int {
            min: 0,
            max: 100,
            step: 5,
        },
        default: "80",
        description: "Master volume in percent (scales all buses)",
        scope: Scope::Live,
        apply: Apply::Command("audio.volume master {}"),
    },
    SettingDef {
        key: "audio.effects",
        kind: Kind::Int {
            min: 0,
            max: 100,
            step: 5,
        },
        default: "80",
        description: "Volume of the game sounds (bike, wind, tyres, menu, event cues) in percent",
        scope: Scope::Live,
        apply: Apply::Command("audio.volume effects {}"),
    },
    SettingDef {
        key: "audio.others",
        kind: Kind::Int {
            min: 0,
            max: 100,
            step: 5,
        },
        default: "80",
        description: "Volume of the other riders' bikes in percent (a part of the effects: master × effects × others)",
        scope: Scope::Live,
        apply: Apply::Command("audio.volume others {}"),
    },
    SettingDef {
        key: "audio.music",
        kind: Kind::Int {
            min: 0,
            max: 100,
            step: 5,
        },
        default: "60",
        description: "Music volume in percent (no music yet: not on the Audio page until there is)",
        scope: Scope::Live,
        apply: Apply::Command("audio.volume music {}"),
    },
    SettingDef {
        key: "audio.voice",
        kind: Kind::Int {
            min: 0,
            max: 100,
            step: 5,
        },
        default: "100",
        description: "Voice chat volume in percent (voice chat comes in Phase 6)",
        scope: Scope::Live,
        apply: Apply::Command("audio.volume voice {}"),
    },
    SettingDef {
        key: "audio.mute",
        kind: Kind::Bool,
        default: "off",
        description: "Mute all sound",
        scope: Scope::Live,
        apply: Apply::Command("audio.mute {}"),
    },
    SettingDef {
        key: "audio.output",
        kind: Kind::Text,
        default: "default",
        description: "Output device by name (audio.devices lists them), or default; a missing device falls back to the default",
        scope: Scope::Live,
        apply: Apply::Command("audio.output \"{}\""),
    },
    // Voice chat (spec §2.4, §7, M8): always on like a call; every change
    // is handed to the voice controller by `voice.apply`. The old
    // `voice.enabled` is gone (spec §7.1.7 Q16: its off is *My voice* and
    // *I hear* both off; [`Settings::migrate_voice`]).
    SettingDef {
        key: "voice.mic_muted",
        kind: Kind::Bool,
        default: "off",
        description: "My voice off: the own microphone muted now (M, gamepad Select); every shared ride starts with My voice off, so it is not remembered for the next",
        scope: Scope::Live,
        apply: Apply::Command("voice.mute-mic {}"),
    },
    SettingDef {
        key: "voice.speaker_muted",
        kind: Kind::Bool,
        default: "off",
        description: "Speaker muted: no voices (Shift+M, gamepad R3); game sounds stay",
        scope: Scope::Live,
        apply: Apply::Command("voice.apply speaker_muted {}"),
    },
    SettingDef {
        key: "voice.volume",
        kind: Kind::Int {
            min: 0,
            max: 200,
            step: 10,
        },
        default: "100",
        description: "Voice volume in percent",
        scope: Scope::Live,
        apply: Apply::Command("voice.apply volume {}"),
    },
    SettingDef {
        key: "voice.spatial",
        kind: Kind::Bool,
        default: "on",
        description: "Spatial voice: riders further away sound quieter, fading from 5 m to silence at 10 m; selected riders (Voice room) at full volume at any distance (off: the same volume up to 10 m)",
        scope: Scope::Live,
        apply: Apply::Command("voice.apply spatial {}"),
    },
    SettingDef {
        key: "voice.max_voices",
        kind: Kind::Int {
            min: 1,
            max: 32,
            step: 1,
        },
        default: "24",
        description: "Hear at most this many riders at once (those talking first, then the nearest)",
        scope: Scope::Live,
        apply: Apply::Command("voice.apply max_voices {}"),
    },
    SettingDef {
        key: "voice.my_voice",
        kind: Kind::Choice(&["everybody", "selected"]),
        default: "everybody",
        description: "My voice: whom it reaches while it is on (M) - everybody nearby (up to 10 m; riders who selected you at any distance) or the selected riders (voice.select WHO); off nobody hears you",
        scope: Scope::Live,
        apply: Apply::Command("voice.apply my_voice {}"),
    },
    SettingDef {
        key: "voice.i_hear",
        kind: Kind::Choice(&["everybody", "selected", "nobody"]),
        default: "everybody",
        description: "I hear: everybody nearby (up to 10 m), only the selected riders at any distance (voice.select WHO), or nobody (others may still hear you)",
        scope: Scope::Live,
        apply: Apply::Command("voice.apply i_hear {}"),
    },
    SettingDef {
        key: "voice.first_call_notice",
        kind: Kind::Bool,
        default: "on",
        description: "Show the voice notice (My voice is off, M turns it on; whom you hear) at the next call; off once shown",
        scope: Scope::Live,
        apply: Apply::Command("voice.apply first_call_notice {}"),
    },
    SettingDef {
        key: "voice.input",
        kind: Kind::Text,
        default: "default",
        description: "Microphone by name (default: the system's)",
        scope: Scope::Live,
        apply: Apply::Command("voice.apply input {}"),
    },
    SettingDef {
        key: "voice.output",
        kind: Kind::Text,
        default: "default",
        description: "Speaker for voices by name (default: the system's)",
        scope: Scope::Live,
        apply: Apply::Command("voice.apply output {}"),
    },
    // The echo test page (spec 7.1.14): its voice threshold, drawn on
    // the level meter and set there with ← / →.
    SettingDef {
        key: "voice.gate_db",
        kind: Kind::Int {
            min: ocw_voice::echo_test::MIN_GATE_DB,
            max: ocw_voice::echo_test::MAX_GATE_DB,
            step: 1,
        },
        default: "-45",
        description: "Voice threshold in dBFS (-70 to -10): above it the microphone counts as speaking - the echo test's speaking lamp and the line on its level meter",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "audio.echo_bot",
        kind: Kind::Bool,
        default: "off",
        description: "Echo test: your own Echo rider rides beside you and plays your microphone back to you (only you see and hear it)",
        scope: Scope::Live,
        apply: Apply::Command("voice.apply echo {}"),
    },
    SettingDef {
        key: "audio.echo_delay_ms",
        kind: Kind::Int {
            min: 20,
            max: 3000,
            step: 100,
        },
        default: "2000",
        description: "Echo test: how long the Echo rider waits before playing you back (ms)",
        scope: Scope::Live,
        apply: Apply::Command("voice.apply echo_delay_ms {}"),
    }, // Accessibility (spec §3.2.1 M9).
    SettingDef {
        key: "display.ui_scale",
        kind: Kind::Int {
            min: 100,
            max: 200,
            step: 25,
        },
        default: "100",
        description: "Size of the HUD's text and panels in percent (the menu is sized by the window height already)",
        scope: Scope::Live,
        apply: Apply::Command("ui.scale {}"),
    },
    SettingDef {
        key: "display.palette",
        kind: Kind::Choice(&["standard", "colour-safe"]),
        default: "standard",
        description: "Status colours of the HUD and the menu: standard, or colour-safe (blue to orange, for red-green colour blindness); icons and words stay",
        scope: Scope::Live,
        apply: Apply::Command("ui.palette {}"),
    },
    SettingDef {
        key: "display.high_contrast",
        kind: Kind::Bool,
        default: "off",
        description: "High-contrast HUD: opaque black panels with white text",
        scope: Scope::Live,
        apply: Apply::Command("ui.contrast {}"),
    },
    SettingDef {
        key: "display.reduced_motion",
        kind: Kind::Bool,
        default: "off",
        description: "Reduced motion: no camera shake and no flashing HUD warnings",
        scope: Scope::Live,
        apply: Apply::Command("ui.motion {}"),
    },
    SettingDef {
        key: "controls.pad_confirm",
        kind: Kind::Choice(&["south", "east"]),
        default: "south",
        description: "The gamepad's Confirm button in the menu: south (A / Cross) or east (Nintendo layout); Back is the other",
        scope: Scope::Live,
        apply: Apply::App,
    },
    // The world cache's size (spec 4.7.4 Q5): read by World → Regions
    // (`ocw_ui::regions`) and, with S-2, by the stream's eviction.
    SettingDef {
        key: "world.cache_gb",
        kind: Kind::Int {
            min: 1,
            max: 500,
            step: 1,
        },
        default: "5",
        description: "Largest size of the streamed world tiles (and whole packages) kept on this device, in GB (1 - 500); the oldest go first. Downloaded regions are not counted and never removed by it (spec 4.7.4 Q5)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    // Where to ride's recent places (spec 4.7.5 E6): written by
    // `place.go` (`ocw_ui::places`), newest first.
    SettingDef {
        key: "world.recent_places",
        kind: Kind::Text,
        default: "none",
        description: "The places World -> Where to ride lists as recent, newest first: NAME|LAT|LON separated by ';' (at most 5, degrees), or none; written when you ride from a place (spec 4.7.5 E6)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    // Download on join (spec 4.7.1 *Download on join*, W1): a public or
    // shared ride whose world is missing downloads it from the files site.
    SettingDef {
        key: "worlds.download_on_join",
        kind: Kind::Choice(&["auto", "ask", "off"]),
        default: "auto",
        description: "When a server you join rides a world you do not have: auto = download it from the files site (asks above worlds.ask_above_mb or from an unknown site), ask = always ask first, off = never (install it yourself) (spec 4.7.1)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    // Streaming on join (spec 4.7.4 Q4 (a)): a joined server's missing
    // world streams from its manifest instead of downloading first.
    SettingDef {
        key: "worlds.streaming",
        kind: Kind::Choice(&["on", "off"]),
        default: "on",
        description: "When a server you join rides a world you do not have: on = stream it from the files site into the world cache, the ride starts once its first 5 km are there; off = download the whole world first (as worlds.download_on_join says) (spec 4.7.4 Q4)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "worlds.prepare",
        kind: Kind::Choice(&["on", "kept", "off"]),
        default: "on",
        description: "Load the likely next ride while you are still in the start room (desktop; spec 3.2.8): on = the ride of the open place card, with at most 16 MB from the map server until you press Ride, and the last ride from the files on this computer; kept = both only from the files on this computer, nothing is downloaded before you press Ride (for a metered connection); off = nothing",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "worlds.ask_above_mb",
        kind: Kind::Int {
            min: 0,
            max: 100_000,
            step: 50,
        },
        default: "250",
        description: "Download on join asks before a world larger than this, in MB (0 = always ask) (spec 4.7.1)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "worlds.extra_hosts",
        kind: Kind::Text,
        default: "none",
        description: "More files sites worlds may be downloaded and streamed from, besides the built-in ones: host or host:port, comma separated, https only (spec 4.7.1 Pinned hosts); none = only the built-in sites",
        scope: Scope::Live,
        apply: Apply::App,
    },
    // The GPX import's off-road rule (spec 2.7 Q3 (d)): read by Navi →
    // GPX import and `ride.import-gpx`, stored with each imported route.
    SettingDef {
        key: "route.offroad_min_m",
        kind: Kind::Int {
            min: 20,
            max: 500,
            step: 10,
        },
        default: "80",
        description: "GPX import: the shortest stretch away from the roads, in m of GPS track (20 - 500), that becomes an off-road part of the route ridden through the terrain; shorter ones follow the roads. Stored with each imported route (spec 2.7 Q3)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    SettingDef {
        key: "route.offroad_away_m",
        kind: Kind::Int {
            min: 10,
            max: 100,
            step: 5,
        },
        default: "30",
        description: "GPX import: how far from every road, in m (10 - 100), the GPS points of such a stretch must all be; closer ones follow the roads (GPS drift, a lay-by). Stored with each imported route (spec 2.7 Q3)",
        scope: Scope::Live,
        apply: Apply::App,
    },
    // Key and button bindings (spec §3.2.1 M9, `bindings`): one key and
    // one gamepad button per ride action; read by the apps' input.
    keys_binding!("keys.faster", "Up", "Key: Faster (power +)"),
    binding!(
        "pad.faster",
        "DPadUp",
        PAD_CHOICES,
        "Gamepad button: Faster (power +)"
    ),
    keys_binding!("keys.stop", "Down", "Key: Slower (power −)"),
    binding!(
        "pad.stop",
        "none",
        PAD_CHOICES,
        "Gamepad button: Slower (power −)"
    ),
    keys_binding!("keys.steer_left", "Left", "Key: Steer left"),
    binding!(
        "pad.steer_left",
        "none",
        PAD_CHOICES,
        "Gamepad button: Steer left"
    ),
    keys_binding!("keys.steer_right", "Right", "Key: Steer right"),
    binding!(
        "pad.steer_right",
        "none",
        PAD_CHOICES,
        "Gamepad button: Steer right"
    ),
    keys_binding!("keys.autodrive", "A", "Key: Autodrive on / off"),
    binding!(
        "pad.autodrive",
        "South",
        PAD_CHOICES,
        "Gamepad button: Autodrive on / off"
    ),
    keys_binding!("keys.wild", "W", "Key: Wild mode on / off"),
    binding!(
        "pad.wild",
        "West",
        PAD_CHOICES,
        "Gamepad button: Wild mode on / off"
    ),
    keys_binding!("keys.u_turn", "U", "Key: U-turn (free ride)"),
    binding!(
        "pad.u_turn",
        "East",
        PAD_CHOICES,
        "Gamepad button: U-turn (free ride)"
    ),
    keys_binding!("keys.rejoin", "J", "Key: Back to the route"),
    binding!(
        "pad.rejoin",
        "North",
        PAD_CHOICES,
        "Gamepad button: Back to the route"
    ),
    keys_binding!(
        "keys.exit_left",
        "Delete,Q",
        "Key: Junction: exit left – turns the exit choice counterclockwise around the junction (wraps around)"
    ),
    binding!(
        "pad.exit_left",
        "DPadLeft",
        PAD_CHOICES,
        "Gamepad button: Junction: exit left – turns the exit choice counterclockwise around the junction (wraps around)"
    ),
    keys_binding!(
        "keys.exit_right",
        "PageDown,E",
        "Key: Junction: exit right – turns the exit choice clockwise around the junction (wraps around)"
    ),
    binding!(
        "pad.exit_right",
        "DPadRight",
        PAD_CHOICES,
        "Gamepad button: Junction: exit right – turns the exit choice clockwise around the junction (wraps around)"
    ),
    keys_binding!(
        "keys.camera",
        "C",
        "Key: Camera reset (the chase camera back behind the rider, spec 3.2.6)"
    ),
    binding!(
        "pad.camera",
        "R3",
        PAD_CHOICES,
        "Gamepad button: Camera reset (R3, the right stick's click, spec 3.2.6 Q3)"
    ),
    keys_binding!(
        "keys.photo",
        "P",
        "Key: Take a photo (as the console's screenshot: the activities folder, in the browser the chosen folder or a download)"
    ),
    binding!(
        "pad.photo",
        "RB",
        PAD_CHOICES,
        "Gamepad button: Take a photo"
    ),
    keys_binding!("keys.video", "V", "Key: Video recording start / stop"),
    binding!(
        "pad.video",
        "none",
        PAD_CHOICES,
        "Gamepad button: Video recording start / stop"
    ),
    keys_binding!("keys.fullscreen", "F11", "Key: Fullscreen on / off"),
    binding!(
        "pad.fullscreen",
        "none",
        PAD_CHOICES,
        "Gamepad button: Fullscreen on / off"
    ),
    keys_binding!("keys.restart", "R", "Key: Restart"),
    binding!(
        "pad.restart",
        "none",
        PAD_CHOICES,
        "Gamepad button: Restart"
    ),
    keys_binding!("keys.strava", "S", "Key: Strava recording start / stop"),
    binding!(
        "pad.strava",
        "L3",
        PAD_CHOICES,
        "Gamepad button: Strava recording start / stop"
    ),
    keys_binding!("keys.god", "G", "Key: Unicorn mode on / off"),
    binding!(
        "pad.god",
        "none",
        PAD_CHOICES,
        "Gamepad button: Unicorn mode on / off"
    ),
    keys_binding!("keys.mute_mic", "M", "Key: Mute the microphone"),
    binding!(
        "pad.mute_mic",
        "Select",
        PAD_CHOICES,
        "Gamepad button: Mute the microphone"
    ),
    keys_binding!("keys.mute_voices", "Shift+M", "Key: Mute the voices"),
    binding!(
        "pad.mute_voices",
        "HoldSelect",
        PAD_CHOICES,
        "Gamepad button: Mute the voices (HoldSelect: Select held for 1 s, a short press stays the microphone's; spec 3.2.6 Q3)"
    ),
    keys_binding!(
        "keys.echo_test",
        "Shift+E",
        "Key: Open the echo test (the microphone's level, record and play back)"
    ),
    binding!(
        "pad.echo_test",
        "none",
        PAD_CHOICES,
        "Gamepad button: Open the echo test"
    ),
    keys_binding!(
        "keys.map",
        "N",
        "Key: Navi - next screen (hidden after the last)"
    ),
    binding!(
        "pad.map",
        "TapLB",
        PAD_CHOICES,
        "Gamepad button: Navi - next screen, hidden after the last (TapLB: LB tapped; held, LB zooms the camera with the right stick)"
    ),
    keys_binding!(
        "keys.map_zoom",
        "Z",
        "Key: Navigation map zoom (auto, 1 - 7)"
    ),
    binding!(
        "pad.map_zoom",
        "DPadDown",
        PAD_CHOICES,
        "Gamepad button: Navigation map zoom (auto, 1 - 7)"
    ),
    keys_binding!(
        "keys.rider_power_up",
        "O",
        "Key: In unicorn mode, more keyboard watts for the rider (there up / down are the unicorn's speed)"
    ),
    binding!(
        "pad.rider_power_up",
        "none",
        PAD_CHOICES,
        "Gamepad button: In unicorn mode, more keyboard watts for the rider"
    ),
    keys_binding!(
        "keys.rider_power_down",
        "K",
        "Key: In unicorn mode, fewer keyboard watts for the rider, down to 0 W"
    ),
    binding!(
        "pad.rider_power_down",
        "none",
        PAD_CHOICES,
        "Gamepad button: In unicorn mode, fewer keyboard watts for the rider, down to 0 W"
    ),
];

/// Settings the browser app does not have (spec §14 Phase 10, B6): the
/// window's fullscreen (the browser has its own), the random start and
/// real weather at the start (the in-browser local server cannot fetch the
/// providers yet). God mode's settings apply in both apps since Phase 13
/// G5 (v3.37); the browser has no video, fullscreen or restart key.
const NOT_IN_BROWSER: &[&str] = &[
    // The page names its server (config.json, spec 11.5 *Join info*).
    "net.server",
    "net.public_server",
    // Subscribed rides need the start room (spec 3.2.8).
    "display.ride_messages",
    // The page names its accounts server (config.json `signin`, `auth=`).
    "account.server",
    "display.fullscreen",
    "ride.random_start",
    "weather.real",
    "keys.video",
    "pad.video",
    "keys.fullscreen",
    "pad.fullscreen",
    "keys.restart",
    "pad.restart",
    // The browser has no folders (spec 3.2.4a): page storage and downloads.
    "files.home",
    // The browser keeps a ride when asked (Download this ride): it ends
    // no ride by itself, so there is no short ride to leave out (spec
    // 3.2.4a).
    "activities.min_duration",
    "activities.min_distance",
    // Hosting needs the desktop app (browsers cannot open a port).
    "host.upnp",
    "host.voice",
    // The browser has no API upload (spec 2.8.1: the simple upload only).
    "strava.auto_upload",
    // The desktop's OpenXR headset and its monitor mirror (spec 14 Phase
    // 11); the browser's headset is WebXR (Enter VR on the page). The bike
    // computer's size and tilt apply in both.
    "vr.enabled",
    "vr.runtime",
    "vr.mirror",
    // Road traffic only in the desktop app (spec 14 Phase 18 Q9 (b));
    // aircraft and UFOs everywhere.
    "traffic.road",
    "traffic.manners",
    "traffic.live_road",
];

/// Whether `key` takes effect on `platform` (the menu hides the others,
/// `get` lists only these, `set` keeps the rest without applying it).
pub fn applies(key: &str, platform: crate::menu::model::Platform) -> bool {
    match platform {
        crate::menu::model::Platform::Desktop => true,
        crate::menu::model::Platform::Browser => !NOT_IN_BROWSER.contains(&key),
    }
}

/// The setting registered under `key`.
pub fn def(key: &str) -> Option<&'static SettingDef> {
    SETTINGS.iter().find(|d| d.key == key)
}

impl SettingDef {
    /// Parses a value as typed in the console.
    pub fn parse(&self, text: &str) -> Result<Value, String> {
        let text = text.trim();
        match self.kind {
            Kind::Bool => match text.to_ascii_lowercase().as_str() {
                "on" | "true" | "yes" | "1" => Ok(Value::Bool(true)),
                "off" | "false" | "no" | "0" => Ok(Value::Bool(false)),
                _ => Err(format!("{}: expected on or off, not {text:?}", self.key)),
            },
            Kind::Int { .. } => {
                let v = text
                    .parse::<i64>()
                    .map_err(|_| format!("{}: expected a whole number, not {text:?}", self.key))?;
                self.check(Value::Int(v))
            }
            Kind::Choice(choices) => choices
                .iter()
                .find(|c| c.eq_ignore_ascii_case(text))
                .copied()
                // The render distance (spec 4.7.4 Q12): another number –
                // a value stored before the slider's steps – is the
                // nearest step.
                .or_else(|| {
                    (self.key == "display.view_distance")
                        .then(|| crate::view_distance::nearest_choice(text))
                        .flatten()
                })
                .map(|c| Value::Text(c.to_string()))
                .ok_or_else(|| {
                    format!(
                        "{}: expected one of {}, not {text:?}",
                        self.key,
                        choices.join(", ")
                    )
                }),
            Kind::Text => {
                if text.is_empty() {
                    Err(format!("{}: expected a name", self.key))
                } else if text.chars().count() > MAX_TEXT_LEN || text.contains(['\n', '"']) {
                    Err(format!(
                        "{}: at most {MAX_TEXT_LEN} characters on one line, without quotes",
                        self.key
                    ))
                } else if self.key == crate::public::SETTING {
                    // default, off or a join info URL.
                    crate::public::resolve(text).map(|_| Value::Text(text.to_string()))
                } else if self.key == crate::public::ACCOUNT_SETTING {
                    // default, off or an accounts server URL.
                    crate::public::resolve_account(text).map(|_| Value::Text(text.to_string()))
                } else {
                    Ok(Value::Text(text.to_string()))
                }
            }
            Kind::Keys => crate::bindings::parse_keys(text)
                .map(Value::Text)
                .map_err(|e| format!("{}: {e}", self.key)),
            Kind::NaviScreens => navi_config::parse_screens(text)
                .map(|s| Value::Text(navi_config::screens_text(&s)))
                .map_err(|e| format!("{}: {e}", self.key)),
            Kind::NaviFields => navi_config::parse_fields(text)
                .map(|f| Value::Text(navi_config::fields_text(&f)))
                .map_err(|e| format!("{}: {e}", self.key)),
        }
    }

    /// Converts a value from the settings file.
    fn value_from_toml(&self, v: &toml::Value) -> Result<Value, String> {
        match (self.kind, v) {
            (Kind::Bool, toml::Value::Boolean(b)) => Ok(Value::Bool(*b)),
            (Kind::Int { .. }, toml::Value::Integer(i)) => self.check(Value::Int(*i)),
            (
                Kind::Choice(_) | Kind::Text | Kind::Keys | Kind::NaviScreens | Kind::NaviFields,
                toml::Value::String(s),
            ) => self.parse(s),
            (_, other) => Err(format!(
                "{}: expected {}, not {other}",
                self.key,
                self.kind_text()
            )),
        }
    }

    fn check(&self, v: Value) -> Result<Value, String> {
        match (self.kind, &v) {
            (Kind::Int { min, max, .. }, Value::Int(i)) if !(min..=max).contains(i) => Err(
                format!("{}: {i} is out of range ({min} to {max})", self.key),
            ),
            _ => Ok(v),
        }
    }

    /// The default value.
    pub fn default_value(&self) -> Value {
        self.parse(self.default)
            .expect("registry defaults are valid (tested)")
    }

    /// "on / off", "0 to 100", "chase, side, top"; a long list shortened
    /// ("preset, 1, 2 … 60, unlimited").
    pub fn kind_text(&self) -> String {
        match self.kind {
            Kind::Bool => "on / off".into(),
            Kind::Int { min, max, .. } => format!("{min} to {max}"),
            Kind::Choice(c) if c.len() > 12 => format!(
                "{}, {}, {} … {}, {}",
                c[0],
                c[1],
                c[2],
                c[c.len() - 2],
                c[c.len() - 1]
            ),
            Kind::Choice(c) => c.join(", "),
            Kind::Text => "a name".into(),
            Kind::Keys => "a key, or two with a comma (A, Up, Delete,Q, F5, Shift+M, none)".into(),
            Kind::NaviScreens => {
                "map, ride, climb, totals, status, own1 to own8, each once with commas, or NAME:off"
                    .into()
            }
            Kind::NaviFields => format!("1, 2, 4, 6 or 8 of {}", navi_config::words()),
        }
    }

    /// The value one step down (`dir` < 0) or up from `v`, for menus:
    /// toggles a switch, moves a number by its step (within the range),
    /// cycles through the choices; leaves text as it is.
    pub fn step(&self, v: &Value, dir: i32) -> Value {
        match (self.kind, v) {
            (Kind::Bool, Value::Bool(b)) => Value::Bool(!b),
            (Kind::Int { min, max, step }, Value::Int(i)) => {
                Value::Int((i + step * i64::from(dir.signum())).clamp(min, max))
            }
            (Kind::Choice(c), Value::Text(s)) => {
                let n = c.len() as i32;
                let at = c.iter().position(|x| x == s).unwrap_or(0) as i32;
                Value::Text(c[(at + dir.signum()).rem_euclid(n) as usize].to_string())
            }
            (Kind::Text, Value::Text(_)) => v.clone(),
            // From the first key on, one key (a list becomes one key).
            (Kind::Keys, Value::Text(s)) => {
                let first = crate::bindings::key_list(s).next().unwrap_or("none");
                Value::Text(
                    crate::bindings::step_choice(crate::bindings::KEY_CHOICES, first, dir).into(),
                )
            }
            // (The menu has pages for these, `menu::navi`:) the first
            // screen goes last, or back; the first field's next value.
            (Kind::NaviScreens, Value::Text(s)) => {
                let mut l = navi_config::parse_screens(s)
                    .unwrap_or_else(|_| navi_config::default_screens());
                if dir > 0 {
                    l.rotate_left(1);
                } else {
                    l.rotate_right(1);
                }
                Value::Text(navi_config::screens_text(&l))
            }
            (Kind::NaviFields, Value::Text(s)) => match navi_config::parse_fields(s) {
                Ok(mut f) => {
                    f[0] = f[0].step(dir);
                    Value::Text(navi_config::fields_text(&f))
                }
                Err(_) => self.default_value(),
            },
            _ => self.default_value(),
        }
    }

    /// The console command line that applies `v`, if the setting has one.
    pub fn apply_command(&self, v: &Value) -> Option<String> {
        match self.apply {
            Apply::Command(template) => Some(template.replace("{}", &v.to_string())),
            Apply::Arg(_) | Apply::App => None,
        }
    }

    /// (section, name) in the file.
    fn file_key(&self) -> (&'static str, &'static str) {
        self.key.split_once('.').expect("keys are section.name")
    }
}

/// The GPX import's off-road rule settings (spec 2.7 Q3 (d)).
pub const OFF_ROAD_MIN: &str = "route.offroad_min_m";
pub const OFF_ROAD_AWAY: &str = "route.offroad_away_m";

/// The off-road rule the GPX import matches with (`route.offroad_min_m`,
/// `route.offroad_away_m`; spec 2.7 Q3 (d)).
pub fn off_road_rule(settings: &Settings) -> ocw_world::OffRoadRule {
    let get = |key: &str, default: f64| match settings.get(key) {
        Ok(Value::Int(v)) => v as f64,
        _ => default,
    };
    ocw_world::OffRoadRule::new(
        get(OFF_ROAD_MIN, ocw_world::graph_route::OFF_ROAD_MIN_M),
        get(OFF_ROAD_AWAY, ocw_world::graph_route::OFF_ROAD_AWAY_M),
    )
}

/// Settings that no longer exist; a file that still has them is read
/// without them (no warning) and saved without them: the keyboard's
/// power ±10 W on Page Up / Page Down (removed in v5.18, spec 3.2.2: the
/// keyboard's power is on ↑ / ↓ only, Page Down chooses the junction's
/// exit to the right); the switch *record this ride* `ride.record`
/// (removed in v9.07, spec 3.2.4a: every ride records); the camera's
/// spring back `controls.camera_return` (spring / stay, replaced by
/// `controls.camera_reset_after` on 2026-12-16, spec 3.2.6: no migration,
/// everyone starts on the default `never`).
pub const RETIRED: &[&str] = &[
    "keys.power_up",
    "keys.power_down",
    "pad.power_up",
    "pad.power_down",
    // The activities folder (v4.85 – v9.03), replaced by the OCW folder
    // `files.home` (spec 3.2.4a): its folder is moved at the first start.
    "activities.folder",
    "ride.record",
    // Replaced by `controls.camera_reset_after` (spec 3.2.6, C3: the old
    // value is not carried over).
    "controls.camera_return",
];

/// Saved values that were the default before it changed: read as not set,
/// so the new default applies (`bind --reset` before v5.18 wrote every
/// default into the file). The junction exits' keys Q / E became
/// Delete / Page Down with Q / E kept as second keys (v5.18).
pub const OLD_DEFAULTS: &[(&str, &str)] = &[("keys.exit_left", "Q"), ("keys.exit_right", "E")];

/// The settings of this app: the file's content and the session values.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// `settings.toml` as read, with saved changes (unknown keys kept).
    doc: toml::Table,
    /// Session-only values (`set --temp`, command-line options).
    session: BTreeMap<&'static str, (Value, Source)>,
}

impl Settings {
    /// Reads settings from the file text. Returns them and the warnings
    /// (unknown keys, invalid values); a syntax error is an error.
    pub fn parse(text: &str) -> Result<(Self, Vec<String>), String> {
        let doc: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut s = Self {
            doc,
            session: BTreeMap::new(),
        };
        s.forget_retired();
        s.migrate_voice();
        let mut warnings = Vec::new();
        for key in s.unknown_keys() {
            warnings.push(format!("unknown setting {key} (kept in the file)"));
        }
        for d in SETTINGS {
            if let Some(Err(e)) = s.file_entry(d).map(|v| d.value_from_toml(v)) {
                warnings.push(format!("{e}; using the default {}", d.default));
            }
        }
        Ok((s, warnings))
    }

    /// Reads the file; a missing file means all defaults.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(path: &Path) -> Result<(Self, Vec<String>), String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Self::default(), Vec::new())),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// The file's content (known and unknown keys).
    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(&self.doc).expect("a TOML table serializes")
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(path, self.to_toml()).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The rider's volume and Block for other riders ([`VOICE_RIDERS`]);
    /// broken entries are skipped, volumes held in range.
    pub fn voice_riders(&self) -> ocw_voice::riders::RiderPrefs {
        use ocw_voice::riders::{RiderPref, clamp_volume};
        let mut out = ocw_voice::riders::RiderPrefs::new();
        let Some(t) = self.doc.get(VOICE_RIDERS).and_then(|v| v.as_table()) else {
            return out;
        };
        for (key, v) in t.iter().take(MAX_VOICE_RIDERS) {
            let Some(e) = v.as_table() else {
                continue;
            };
            let pref = RiderPref {
                name: e
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or_default()
                    .to_owned(),
                volume_pct: e
                    .get("volume")
                    .and_then(|n| n.as_integer())
                    .map_or(ocw_voice::riders::DEFAULT_VOLUME_PCT, clamp_volume),
                blocked: e.get("blocked").and_then(|b| b.as_bool()).unwrap_or(false),
                selected: e.get("selected").and_then(|b| b.as_bool()).unwrap_or(false),
            };
            if !pref.is_default() {
                out.insert(key.clone(), pref);
            }
        }
        out
    }

    /// Remembers the choice for one rider (to be saved); a choice back at
    /// the defaults is forgotten.
    pub fn set_voice_rider(&mut self, key: &str, pref: &ocw_voice::riders::RiderPref) {
        let section = self
            .doc
            .entry(VOICE_RIDERS)
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        if !section.is_table() {
            *section = toml::Value::Table(toml::Table::new());
        }
        let t = section.as_table_mut().expect("a table");
        if pref.is_default() {
            t.remove(key);
        } else {
            let mut e = toml::Table::new();
            e.insert("name".into(), toml::Value::String(pref.name.clone()));
            e.insert(
                "volume".into(),
                toml::Value::Integer(i64::from(pref.volume_pct)),
            );
            e.insert("blocked".into(), toml::Value::Boolean(pref.blocked));
            e.insert("selected".into(), toml::Value::Boolean(pref.selected));
            t.insert(key.to_owned(), toml::Value::Table(e));
        }
        if t.is_empty() {
            self.doc.remove(VOICE_RIDERS);
        }
    }

    /// Keys in the file the registry does not know, as `section.name`.
    pub fn unknown_keys(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (section, v) in self.doc.iter().filter(|(s, _)| s.as_str() != VOICE_RIDERS) {
            match v {
                toml::Value::Table(t) => {
                    for name in t.keys() {
                        let key = format!("{section}.{name}");
                        if def(&key).is_none() {
                            out.push(key);
                        }
                    }
                }
                _ => out.push(section.clone()),
            }
        }
        out
    }

    fn file_entry(&self, d: &SettingDef) -> Option<&toml::Value> {
        let (section, name) = d.file_key();
        self.doc.get(section)?.as_table()?.get(name)
    }

    /// The value from the file, if it is there and valid.
    pub fn file_value(&self, key: &str) -> Option<Value> {
        let d = def(key)?;
        self.file_entry(d).and_then(|v| d.value_from_toml(v).ok())
    }

    /// The current value and where it comes from.
    pub fn get_with_source(&self, key: &str) -> Result<(Value, Source), String> {
        let d = def(key).ok_or_else(|| unknown(key))?;
        if let Some((v, s)) = self.session.get(d.key) {
            return Ok((v.clone(), *s));
        }
        Ok(match self.file_value(key) {
            Some(v) => (v, Source::File),
            None => (d.default_value(), Source::Default),
        })
    }

    /// The bots' power range and spread from `bots.power_min`,
    /// `bots.power_max` and `bots.power_spread` (a minimum above the
    /// maximum is swapped; spec 14 Phase 12 *Bots' power range*).
    pub fn bot_power(&self) -> ocw_server::botpower::BotPower {
        use ocw_server::botpower::{BotPower, BotSpread};
        let d = BotPower::default();
        let w = |k: &str, d: f64| match self.get(k) {
            Ok(Value::Int(n)) => n as f64,
            _ => d,
        };
        let spread = match self.get("bots.power_spread") {
            Ok(Value::Text(t)) => BotSpread::parse(&t).unwrap_or_default(),
            _ => BotSpread::default(),
        };
        BotPower::new(
            w("bots.power_min", d.min_w),
            w("bots.power_max", d.max_w),
            spread,
        )
    }

    pub fn get(&self, key: &str) -> Result<Value, String> {
        self.get_with_source(key).map(|(v, _)| v)
    }

    /// Sets a value to be saved (`set KEY VALUE`); it replaces a session
    /// value of the key too.
    pub fn set(&mut self, key: &str, text: &str) -> Result<Value, String> {
        let d = def(key).ok_or_else(|| unknown(key))?;
        let v = d.parse(text)?;
        let (section, name) = d.file_key();
        let table = self
            .doc
            .entry(section)
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        if !table.is_table() {
            // A top-level value with the section's name: replaced.
            *table = toml::Value::Table(toml::Table::new());
        }
        table
            .as_table_mut()
            .expect("a table")
            .insert(name.to_string(), v.to_toml());
        self.session.remove(d.key);
        Ok(v)
    }

    /// Back to the default: the key leaves the file (an emptied section
    /// too) and the session; the next save writes the file without it.
    pub fn unset(&mut self, key: &str) -> Result<(), String> {
        let d = def(key).ok_or_else(|| unknown(key))?;
        let (section, name) = d.file_key();
        self.remove_entry(section, name);
        self.session.remove(d.key);
        Ok(())
    }

    fn remove_entry(&mut self, section: &str, name: &str) {
        if let Some(t) = self.doc.get_mut(section).and_then(|v| v.as_table_mut()) {
            t.remove(name);
            if t.is_empty() {
                self.doc.remove(section);
            }
        }
    }

    /// The voice settings before the Voice page's two rows (spec §7.1.7
    /// Q16), read into the new ones and dropped from the file (the next
    /// save writes only the new keys): `voice.heard_by` → `voice.my_voice`
    /// (`no_one` → everybody with My voice off, as every ride starts;
    /// `nearby` → everybody; `selected` → selected), `voice.room` →
    /// `voice.i_hear` (everybody / selected), `voice.enabled = off` →
    /// `voice.i_hear = nobody` (both rows off: the old voice off; My voice
    /// starts off anyway). A new key already in the file wins. The
    /// selected riders (`[voice_riders]`) are not touched.
    fn migrate_voice(&mut self) {
        let Some(voice) = self.doc.get_mut("voice").and_then(|v| v.as_table_mut()) else {
            return;
        };
        let text = |v: Option<toml::Value>| v.and_then(|v| v.as_str().map(str::to_owned));
        let heard_by = text(voice.remove("heard_by"));
        let room = text(voice.remove("room"));
        let enabled = voice.remove("enabled").and_then(|v| v.as_bool());
        let my_voice = heard_by
            .as_deref()
            .and_then(ocw_voice::audience::HeardBy::parse)
            .map(|h| ocw_voice::audience::MyVoice::from_heard_by(h).1);
        let i_hear = if enabled == Some(false) {
            Some(ocw_voice::audience::Listen::Nobody)
        } else {
            room.as_deref()
                .and_then(ocw_voice::audience::Listen::parse)
                .filter(|l| *l != ocw_voice::audience::Listen::Nobody)
        };
        // Only what differs from the defaults is written, as `set` would.
        if let Some(m) = my_voice.filter(|m| *m != Default::default()) {
            voice
                .entry("my_voice")
                .or_insert_with(|| toml::Value::String(m.key().into()));
        }
        if let Some(l) = i_hear.filter(|l| *l != Default::default()) {
            voice
                .entry("i_hear")
                .or_insert_with(|| toml::Value::String(l.key().into()));
        }
        if voice.is_empty() {
            self.doc.remove("voice");
        }
    }

    /// Drops the [`RETIRED`] settings and the saved [`OLD_DEFAULTS`].
    fn forget_retired(&mut self) {
        for key in RETIRED {
            let (section, name) = key.split_once('.').expect("section.name");
            self.remove_entry(section, name);
        }
        for (key, old) in OLD_DEFAULTS {
            let (section, name) = key.split_once('.').expect("section.name");
            let saved = self
                .doc
                .get(section)
                .and_then(|t| t.get(name))
                .and_then(|v| v.as_str());
            if saved.is_some_and(|v| v.eq_ignore_ascii_case(old)) {
                self.remove_entry(section, name);
            }
        }
    }

    /// Sets a value for this session only (`set --temp`).
    pub fn set_temp(&mut self, key: &str, text: &str) -> Result<Value, String> {
        let d = def(key).ok_or_else(|| unknown(key))?;
        let v = d.parse(text)?;
        self.session.insert(d.key, (v.clone(), Source::Temp));
        Ok(v)
    }

    /// A command-line option overrides the setting for this session.
    pub fn set_command_line(&mut self, key: &str, v: Value) {
        if let Some(d) = def(key) {
            self.session.insert(d.key, (v, Source::CommandLine));
        }
    }

    /// The command lines that apply the settings at the start, in
    /// registry order (before `autoexec.cfg` and `--cmd`). Settings at
    /// their default are skipped: the app starts with the defaults anyway.
    pub fn startup_commands(&self) -> Vec<String> {
        SETTINGS
            .iter()
            .filter_map(|d| {
                let (v, source) = self.get_with_source(d.key).ok()?;
                if source == Source::Default {
                    return None;
                }
                d.apply_command(&v)
            })
            .collect()
    }

    /// `key = value (source)`.
    pub fn line(&self, key: &str) -> Result<String, String> {
        let (v, source) = self.get_with_source(key)?;
        Ok(format!("{key} = {v} ({source})"))
    }
}

fn unknown(key: &str) -> String {
    format!("unknown setting {key:?} (get lists them)")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An old settings file with the camera's `camera_return` (spec 3.2.6,
    /// replaced by *Reset camera view after* on 2026-12-16) loads without
    /// a warning, drops the old key on save, and starts on the new
    /// setting's default `never` – whatever the old value was (C3: no
    /// migration).
    #[test]
    fn an_old_camera_return_loads_and_is_dropped() {
        for old in ["spring", "stay"] {
            let text = format!("[controls]\ncamera_return = \"{old}\"\ninvert_y = true\n");
            let (s, warnings) = Settings::parse(&text).expect("loads");
            assert!(warnings.is_empty(), "{old}: {warnings:?}");
            assert!(s.unknown_keys().is_empty());
            assert_eq!(
                s.get("controls.camera_reset_after").unwrap().to_string(),
                "never"
            );
            assert_eq!(s.get("controls.invert_y").unwrap().to_string(), "on");
            assert!(!s.to_toml().contains("camera_return"), "{}", s.to_toml());
            assert!(
                s.get("controls.camera_return").is_err(),
                "not a setting any more"
            );
        }
        let (mut s, _) = Settings::parse("").unwrap();
        for v in ["2s", "10s", "20s", "30s", "never"] {
            s.set("controls.camera_reset_after", v).unwrap();
            assert_eq!(s.get("controls.camera_reset_after").unwrap().to_string(), v);
        }
        assert!(s.set("controls.camera_reset_after", "5s").is_err());
        assert!(s.to_toml().contains("camera_reset_after = \"never\""));
    }

    #[test]
    fn the_ground_detail_setting_defaults_to_the_preset() {
        // Spec 4.6.2 Q1: off / low / full override the quality preset,
        // auto (the default) follows it.
        let d = def("display.ground_detail").unwrap();
        assert_eq!(d.default, "auto");
        assert_eq!(d.kind, Kind::Choice(&["auto", "off", "low", "full"]));
        assert!(matches!(d.apply, Apply::Command("ground_detail {}")));
        let mut s = Settings::default();
        assert_eq!(
            s.get("display.ground_detail"),
            Ok(Value::Text("auto".into()))
        );
        s.set("display.ground_detail", "full").unwrap();
        assert_eq!(
            s.get("display.ground_detail"),
            Ok(Value::Text("full".into()))
        );
        assert!(s.set("display.ground_detail", "lots").is_err());
    }

    /// The per-rider voice choices (spec §7.1.7 Q9) survive a save and a
    /// load, are no unknown keys, and broken entries do no harm.
    #[test]
    fn voice_riders_round_trip() {
        use ocw_voice::riders::RiderPref;
        let mut s = Settings::default();
        assert!(s.voice_riders().is_empty());
        let bea = RiderPref {
            volume_pct: 150,
            ..RiderPref::new("Bea Climber")
        };
        let ada = RiderPref {
            blocked: true,
            ..RiderPref::new("Ada Rider")
        };
        // A selected rider (spec §7.1.3, §7.1.7 Q8): remembered like a block.
        let cleo = RiderPref {
            selected: true,
            ..RiderPref::new("Cleo Sprinter")
        };
        s.set_voice_rider("name:ride.example.org/Bea Climber", &bea);
        s.set_voice_rider("acct:acc-1", &ada);
        s.set_voice_rider("acct:acc-3", &cleo);
        let text = s.to_toml();
        assert!(text.contains("selected = true"), "{text}");
        let (back, warnings) = Settings::parse(&text).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let prefs = back.voice_riders();
        assert_eq!(prefs.len(), 3);
        assert_eq!(prefs["name:ride.example.org/Bea Climber"], bea);
        assert_eq!(prefs["acct:acc-1"], ada);
        assert_eq!(prefs["acct:acc-3"], cleo);
        // Back to the defaults: forgotten, the section gone with the last.
        let mut back = back;
        back.set_voice_rider("acct:acc-3", &RiderPref::new("Cleo Sprinter"));
        back.set_voice_rider("acct:acc-1", &RiderPref::new("Ada Rider"));
        back.set_voice_rider(
            "name:ride.example.org/Bea Climber",
            &RiderPref::new("Bea Climber"),
        );
        assert!(back.voice_riders().is_empty());
        assert!(!back.to_toml().contains("voice_riders"));
        // Broken entries are skipped, volumes held in range.
        let (s, w) = Settings::parse("voice_riders = 3\n[voice]\nvolume = 80\n").unwrap();
        assert!(s.voice_riders().is_empty());
        assert!(w.is_empty(), "{w:?}");
        let (s, _) = Settings::parse(
            "[voice_riders]\nx = 1\n[voice_riders.\"name:local/Cleo\"]\nvolume = 999\n",
        )
        .unwrap();
        let p = s.voice_riders();
        assert_eq!(p.len(), 1);
        assert_eq!(p["name:local/Cleo"].volume_pct, 200);
        // A section that was not a table is replaced on the next change.
        let (mut s, _) = Settings::parse("voice_riders = 3\n").unwrap();
        s.set_voice_rider("acct:z", &ada);
        assert_eq!(s.voice_riders().len(), 1);
    }

    /// Host a ride opens the router's ports by default (spec §7.1.7 Q4);
    /// the browser cannot host, so it has no such setting.
    #[test]
    fn host_upnp_is_on_by_default_and_desktop_only() {
        let s = Settings::default();
        assert_eq!(s.get("host.upnp").unwrap(), Value::Bool(true));
        assert!(applies("host.upnp", crate::menu::model::Platform::Desktop));
        assert!(!applies("host.upnp", crate::menu::model::Platform::Browser));
        let (s, w) = Settings::parse("[host]\nupnp = false\n").unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(s.get("host.upnp").unwrap(), Value::Bool(false));
    }

    /// The desktop signs in at the public accounts server by default (spec
    /// 9.2 H3); `off` and another server are taken, anything else refused;
    /// the browser's page names its own (no setting there).
    #[test]
    fn account_server_is_the_public_one_by_default_and_desktop_only() {
        let mut s = Settings::default();
        assert_eq!(
            s.get("account.server").unwrap(),
            Value::Text("default".into())
        );
        assert!(applies(
            "account.server",
            crate::menu::model::Platform::Desktop
        ));
        assert!(!applies(
            "account.server",
            crate::menu::model::Platform::Browser
        ));
        s.set("account.server", "off").unwrap();
        s.set("account.server", "https://accounts.example.org")
            .unwrap();
        assert!(
            s.set("account.server", "http://accounts.example.org")
                .is_err()
        );
        let (s, w) = Settings::parse("[account]\nserver = \"off\"\n").unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(s.get("account.server").unwrap(), Value::Text("off".into()));
    }

    /// Host a ride has voice chat by default (spec §7.1.7 Q15), saved in
    /// `[host]` like the router switch; desktop only.
    #[test]
    fn host_voice_is_on_by_default_and_desktop_only() {
        let s = Settings::default();
        assert_eq!(s.get("host.voice").unwrap(), Value::Bool(true));
        assert!(applies("host.voice", crate::menu::model::Platform::Desktop));
        assert!(!applies(
            "host.voice",
            crate::menu::model::Platform::Browser
        ));
        let (mut s, w) = Settings::parse("[host]\nvoice = false\n").unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(s.get("host.voice").unwrap(), Value::Bool(false));
        s.set("host.voice", "on").unwrap();
        let text = s.to_toml();
        assert!(
            text.contains("[host]") && text.contains("voice = true"),
            "{text}"
        );
    }

    /// The other riders' photographers are shown by default, in both apps
    /// (spec 2.11 Q5); the setting runs `photographer others on|off`.
    #[test]
    fn others_photographers_are_shown_by_default_in_both_apps() {
        let s = Settings::default();
        assert_eq!(s.get("photographer.others").unwrap(), Value::Bool(true));
        for p in [
            crate::menu::model::Platform::Desktop,
            crate::menu::model::Platform::Browser,
        ] {
            assert!(applies("photographer.others", p));
        }
        let d = def("photographer.others").unwrap();
        assert_eq!(d.scope, Scope::Live);
        assert_eq!(
            d.apply_command(&Value::Bool(false)).as_deref(),
            Some("photographer others off")
        );
        let (s, w) = Settings::parse("[photographer]\nothers = false\n").unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(s.get("photographer.others").unwrap(), Value::Bool(false));
        assert_eq!(s.get("photographer.enabled").unwrap(), Value::Bool(true));
    }

    /// Spec 14 Phase 18, T1: the `[traffic]` rows, Q1's first-start
    /// defaults, the file round trip, the apply commands, Q9's platforms.
    #[test]
    fn traffic_settings_round_trip() {
        use crate::menu::model::Platform;
        let s = Settings::default();
        for (k, v) in [
            ("traffic.enabled", "on"),
            ("traffic.road", "off"),
            ("traffic.manners", "polite"),
            ("traffic.air", "simulated"),
            ("traffic.ufo", "off"),
            ("traffic.sound", "on"),
            ("traffic.live_road", "off"),
        ] {
            assert_eq!(s.get(k).map(|v| v.to_string()).as_deref(), Ok(v), "{k}");
        }
        assert!(
            s.startup_commands().is_empty(),
            "defaults: nothing to apply"
        );
        let mut s = Settings::default();
        s.set("traffic.road", "lunatic").unwrap();
        s.set("traffic.manners", "some_realism").unwrap();
        s.set("traffic.ufo", "often").unwrap();
        s.set("traffic.air", "off").unwrap();
        assert!(s.set("traffic.road", "jammed").is_err());
        let text = s.to_toml();
        assert!(text.contains("[traffic]"), "{text}");
        let (back, warnings) = Settings::parse(&text).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(back.get("traffic.road"), Ok(Value::Text("lunatic".into())));
        assert_eq!(back.get("traffic.ufo"), Ok(Value::Text("often".into())));
        assert_eq!(
            back.startup_commands(),
            [
                "traffic road lunatic",
                "traffic manners some_realism",
                "traffic air off",
                "traffic ufo often",
            ]
        );
        // Q9: road traffic only on the desktop, the sky everywhere.
        for k in ["traffic.road", "traffic.manners", "traffic.live_road"] {
            assert!(applies(k, Platform::Desktop) && !applies(k, Platform::Browser));
        }
        for k in [
            "traffic.enabled",
            "traffic.air",
            "traffic.ufo",
            "traffic.sound",
        ] {
            assert!(applies(k, Platform::Browser), "{k}");
        }
    }

    #[test]
    fn registry_is_valid() {
        let mut keys = std::collections::BTreeSet::new();
        for d in SETTINGS {
            assert!(keys.insert(d.key), "duplicate {}", d.key);
            let (section, name) = d.key.split_once('.').expect("section.name");
            assert!(!section.is_empty() && !name.is_empty() && !name.contains('.'));
            // Defaults parse and are in range; the step stays in range.
            let v = d.parse(d.default).unwrap_or_else(|e| panic!("{e}"));
            for dir in [-1, 1] {
                let stepped = d.step(&v, dir);
                assert!(d.parse(&stepped.to_string()).is_ok(), "{}", d.key);
            }
            assert!(!d.description.is_empty());
            if let Kind::Int { min, max, step } = d.kind {
                assert!(min < max && step > 0);
            }
            if let Apply::Command(c) = d.apply {
                assert!(c.contains("{}"), "{}", d.key);
            }
        }
    }

    #[test]
    fn values_parse_by_type_and_range() {
        let fps = def("display.fps").unwrap();
        assert_eq!(fps.parse("ON"), Ok(Value::Bool(true)));
        assert_eq!(fps.parse("0"), Ok(Value::Bool(false)));
        assert!(fps.parse("maybe").is_err());
        let d = def("trainer.difficulty").unwrap();
        assert_eq!(d.parse(" 80 "), Ok(Value::Int(80)));
        assert!(d.parse("101").unwrap_err().contains("out of range"));
        assert!(d.parse("-1").is_err());
        assert!(d.parse("12.5").is_err());
        let cam = def("display.camera").unwrap();
        assert_eq!(cam.parse("Top"), Ok(Value::Text("top".into())));
        assert!(cam.parse("bird").unwrap_err().contains("chase, side, top"));
    }

    #[test]
    fn text_settings_hold_device_names() {
        let d = def("voice.input").unwrap();
        assert_eq!(
            d.parse(" USB Headset "),
            Ok(Value::Text("USB Headset".into()))
        );
        assert!(d.parse("").is_err());
        assert!(d.parse("a\"b").is_err());
        assert!(d.parse(&"x".repeat(MAX_TEXT_LEN + 1)).is_err());
        let v = Value::Text("USB Headset".into());
        assert_eq!(d.step(&v, 1), v, "devices are stepped by the voice page");
        let (s, warnings) =
            Settings::parse("[voice]\ninput = \"USB Headset\"\nmic_muted = true\n").unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(s.get("voice.input"), Ok(v));
        assert_eq!(s.get("voice.mic_muted"), Ok(Value::Bool(true)));
        // First start: microphone and speaker on (not muted).
        let s = Settings::default();
        assert_eq!(s.get("voice.mic_muted"), Ok(Value::Bool(false)));
        assert_eq!(s.get("voice.speaker_muted"), Ok(Value::Bool(false)));
        assert!(
            def("voice.enabled").is_none(),
            "spec §7.1.7 Q16: no single voice off"
        );
        assert_eq!(s.get("voice.my_voice"), Ok(Value::Text("everybody".into())));
        assert_eq!(s.get("voice.i_hear"), Ok(Value::Text("everybody".into())));
    }

    /// Spec §7.1.7 Q16: the old voice settings (`ocw.toml` or the
    /// browser's `localStorage`, both read by `Settings::parse`) become
    /// the two rows without a warning, and the file keeps only the new
    /// keys; the selected riders stay.
    #[test]
    fn old_voice_settings_are_migrated() {
        let get = |text: &str| {
            let (s, w) = Settings::parse(text).unwrap();
            assert!(w.is_empty(), "{w:?}");
            let t = |k: &str| s.get(k).unwrap().to_string();
            (t("voice.my_voice"), t("voice.i_hear"), s.to_toml())
        };
        let (m, i, toml) = get("[voice]\nheard_by = \"nearby\"\nroom = \"selected\"\n");
        assert_eq!((m.as_str(), i.as_str()), ("everybody", "selected"));
        assert!(
            !toml.contains("heard_by") && !toml.contains("room"),
            "{toml}"
        );
        assert!(toml.contains("i_hear = \"selected\""), "{toml}");
        let (m, i, _) = get("[voice]\nheard_by = \"selected\"\n");
        assert_eq!((m.as_str(), i.as_str()), ("selected", "everybody"));
        // No one: My voice off, which every ride starts with anyway.
        let (m, _, toml) = get("[voice]\nheard_by = \"no_one\"\n");
        assert_eq!(m, "everybody");
        assert!(!toml.contains("voice"), "nothing left to keep: {toml}");
        // The old voice off: both rows off (I hear nobody; My voice starts
        // off), whatever the room said.
        let (_, i, toml) = get("[voice]\nenabled = false\nroom = \"selected\"\nvolume = 80\n");
        assert_eq!(i, "nobody");
        assert!(
            !toml.contains("enabled") && toml.contains("volume = 80"),
            "{toml}"
        );
        let (_, i, _) = get("[voice]\nenabled = true\n");
        assert_eq!(i, "everybody");
        // A new key already there wins.
        let (m, i, _) = get(
            "[voice]\nheard_by = \"selected\"\nmy_voice = \"everybody\"\nroom = \"selected\"\ni_hear = \"nobody\"\n",
        );
        assert_eq!((m.as_str(), i.as_str()), ("everybody", "nobody"));
        // The selection is kept.
        let (s, _) = Settings::parse(
            "[voice]\nheard_by = \"selected\"\n\n[voice_riders.\"name:local/Bea Climber\"]\nname = \"Bea Climber\"\nselected = true\n",
        )
        .unwrap();
        assert!(s.voice_riders()["name:local/Bea Climber"].selected);
        assert_eq!(s.get("voice.my_voice"), Ok(Value::Text("selected".into())));
    }

    #[test]
    fn steps_toggle_clamp_and_cycle() {
        let d = def("trainer.difficulty").unwrap();
        assert_eq!(d.step(&Value::Int(50), 1), Value::Int(55));
        assert_eq!(d.step(&Value::Int(100), 1), Value::Int(100));
        assert_eq!(d.step(&Value::Int(3), -1), Value::Int(0));
        let fps = def("display.fps").unwrap();
        assert_eq!(fps.step(&Value::Bool(false), -1), Value::Bool(true));
        let cam = def("display.camera").unwrap();
        let chase = Value::Text("chase".into());
        assert_eq!(cam.step(&chase, 1), Value::Text("side".into()));
        assert_eq!(cam.step(&chase, -1), Value::Text("top".into()));
    }

    #[test]
    fn toml_round_trip_keeps_unknown_keys() {
        let text = "\
top_level = 3

[display]
fps = true
hud = false
future_option = \"x\"

[sound]
master = 80
";
        let (mut s, warnings) = Settings::parse(text).unwrap();
        assert_eq!(s.get("display.fps"), Ok(Value::Bool(true)));
        assert_eq!(
            s.get_with_source("display.hud"),
            Ok((Value::Bool(false), Source::File))
        );
        assert_eq!(
            s.get_with_source("display.camera"),
            Ok((Value::Text("chase".into()), Source::Default))
        );
        let mut unknown = s.unknown_keys();
        unknown.sort();
        assert_eq!(
            unknown,
            ["display.future_option", "sound.master", "top_level"]
        );
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        s.set("trainer.difficulty", "70").unwrap();
        s.set("display.fps", "off").unwrap();
        let (again, warnings) = Settings::parse(&s.to_toml()).unwrap();
        assert_eq!(warnings.len(), 3);
        assert_eq!(again.get("trainer.difficulty"), Ok(Value::Int(70)));
        assert_eq!(again.get("display.fps"), Ok(Value::Bool(false)));
        assert_eq!(again.get("display.hud"), Ok(Value::Bool(false)));
        let text = again.to_toml();
        assert!(text.contains("future_option = \"x\"") && text.contains("master = 80"));
        assert!(text.contains("top_level = 3"), "{text}");
        assert!(text.contains("[trainer]\ndifficulty = 70"), "{text}");
    }

    #[test]
    fn invalid_values_fall_back_to_the_default_with_a_warning() {
        let text = "[trainer]\ndifficulty = 300\n[display]\ncamera = \"bird\"\nfps = \"yes please\"\nhud = 1\n";
        let (s, warnings) = Settings::parse(text).unwrap();
        assert_eq!(s.get("trainer.difficulty"), Ok(Value::Int(50)));
        assert_eq!(s.get("display.camera"), Ok(Value::Text("chase".into())));
        assert_eq!(s.get("display.fps"), Ok(Value::Bool(false)));
        assert_eq!(s.get("display.hud"), Ok(Value::Bool(true)));
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        assert!(warnings[0].contains("out of range") && warnings[0].contains("default 50"));
        // The invalid entries stay in the file until set again.
        assert!(s.to_toml().contains("difficulty = 300"));
        // A broken file is an error (the caller keeps it, uses defaults).
        assert!(Settings::parse("[display\nfps = true").is_err());
    }

    #[test]
    fn precedence_default_file_temp_command_line() {
        let (mut s, _) = Settings::parse("[ride]\nbots = 2\n").unwrap();
        assert_eq!(s.line("ride.bots").unwrap(), "ride.bots = 2 (saved)");
        s.set_temp("ride.bots", "7").unwrap();
        assert_eq!(
            s.get_with_source("ride.bots"),
            Ok((Value::Int(7), Source::Temp))
        );
        // Temporary values are not saved.
        assert!(s.to_toml().contains("bots = 2"));
        s.set_command_line("ride.bots", Value::Int(9));
        assert_eq!(
            s.get_with_source("ride.bots"),
            Ok((Value::Int(9), Source::CommandLine))
        );
        assert!(!s.to_toml().contains('9'));
        // `set` saves and replaces the session value.
        s.set("ride.bots", "3").unwrap();
        assert_eq!(
            s.get_with_source("ride.bots"),
            Ok((Value::Int(3), Source::File))
        );
        assert!(s.set("ride.bots", "51").is_err());
        assert!(
            s.set("no.such", "1")
                .unwrap_err()
                .contains("unknown setting")
        );
        assert!(s.get("no.such").is_err());
    }

    /// Spec 3.2 H3: a screen or field name this version does not know (a
    /// file of a newer one, a typing mistake) or a list without a screen
    /// on: the default with a warning, the file's text stays; good values
    /// are normalised.
    #[test]
    fn unknown_navi_screens_and_fields_fall_back_to_the_default() {
        let text = "[display]\nnavi_screens = \"map,radar\"\nnavi_ride = \"speed,flux\"\nnavi_totals = \" Clock , energy \"\nnavi_own1 = \"speed,power,cadence\"\nnavi_own2 = 3\n";
        let (s, warnings) = Settings::parse(text).unwrap();
        for key in [
            "display.navi_screens",
            "display.navi_ride",
            "display.navi_own1",
            "display.navi_own2",
        ] {
            assert_eq!(
                s.get(key).unwrap().to_string(),
                def(key).unwrap().default,
                "{key}"
            );
        }
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        assert!(warnings[0].contains("\"radar\""), "{warnings:?}");
        assert_eq!(
            s.get("display.navi_totals").unwrap().to_string(),
            "clock,energy"
        );
        assert!(s.to_toml().contains("map,radar"));
        let mut s = s;
        assert!(s.set("display.navi_screens", "map:off").is_err());
        assert!(s.set("display.navi_ride", "speed,power,cadence").is_err());
        // An older file without any of them: the defaults, no warning.
        let (s, warnings) = Settings::parse("[display]\nmap = false\n").unwrap();
        assert!(warnings.is_empty());
        assert_eq!(
            s.get("display.navi_screens").unwrap().to_string(),
            "map,ride,climb,totals,status"
        );
    }

    /// The registry's defaults are the navi's own.
    #[test]
    fn the_navi_settings_defaults_are_the_navis() {
        let c = crate::menu::navi::config(&Settings::default());
        assert_eq!(c, navi_config::NaviConfig::default());
        for (s, _) in c.screens() {
            if let Some(key) = crate::menu::navi::fields_key(*s) {
                assert_eq!(
                    def(key).unwrap().default,
                    navi_config::fields_text(navi_config::default_fields(*s))
                );
            }
        }
    }

    /// `display.damage` is gone (the user, 2026-11-19: the damage widget
    /// always shows while damage is on): an old value in the file is an
    /// unknown setting, noted and kept, and runs nothing.
    #[test]
    fn the_damage_indicator_switch_is_gone() {
        assert!(def("display.damage").is_none());
        assert!(
            SETTINGS
                .iter()
                .all(|d| !matches!(d.apply, Apply::Command(c) if c.starts_with("hud.damage")))
        );
        let (mut s, warnings) =
            Settings::parse("[display]\ndamage = false\n[ride]\ndamage = true\n").unwrap();
        assert_eq!(
            warnings,
            ["unknown setting display.damage (kept in the file)"]
        );
        assert!(s.get("display.damage").is_err());
        assert!(s.set("display.damage", "on").is_err());
        assert!(
            s.startup_commands()
                .iter()
                .all(|c| !c.contains("hud.damage"))
        );
        assert!(s.to_toml().contains("damage = false"), "kept in the file");
        assert_eq!(s.get("ride.damage"), Ok(Value::Bool(true)));
    }

    #[test]
    fn startup_commands_apply_the_non_default_settings() {
        let (mut s, _) = Settings::parse(
            "[display]\nfps = true\ncamera = \"top\"\nunits = \"imperial\"\n[ride]\nbots = 1\n[controls]\nautodrive = false\n",
        )
        .unwrap();
        s.set_temp("trainer.difficulty", "80").unwrap();
        assert_eq!(
            s.startup_commands(),
            [
                "trainer.difficulty 80",
                "hud.units imperial",
                "fps on",
                "camera.mode top",
            ]
        );
        assert!(Settings::default().startup_commands().is_empty());
    }

    /// The Audio page's settings (M5): saved in `[audio]`, read back, and
    /// applied by their commands.
    #[test]
    fn audio_settings_round_trip() {
        let mut s = Settings::default();
        s.set("audio.master", "55").unwrap();
        s.set("audio.mute", "on").unwrap();
        s.set("audio.output", " USB Audio Device, Analog ").unwrap();
        assert!(s.set("audio.output", "say \"hi\"").is_err());
        assert!(s.set("audio.output", "  ").is_err());
        assert!(s.set("audio.voice", "101").is_err());
        let text = s.to_toml();
        assert!(text.contains("[audio]"), "{text}");
        let (again, warnings) = Settings::parse(&text).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(again.get("audio.master"), Ok(Value::Int(55)));
        assert_eq!(again.get("audio.mute"), Ok(Value::Bool(true)));
        assert_eq!(again.get("audio.effects"), Ok(Value::Int(80)));
        assert_eq!(again.get("audio.others"), Ok(Value::Int(80)));
        assert!(s.set("audio.others", "-5").is_err());
        let out = again.get("audio.output").unwrap();
        assert_eq!(out, Value::Text("USB Audio Device, Analog".into()));
        let d = def("audio.output").unwrap();
        assert_eq!(d.step(&out, 1), out, "text does not step");
        assert_eq!(
            again.startup_commands(),
            [
                "audio.volume master 55",
                "audio.mute on",
                "audio.output \"USB Audio Device, Analog\"",
            ]
        );
        // A number in the file where a name belongs: the default.
        let (bad, w) = Settings::parse("[audio]\noutput = 3\n").unwrap();
        assert_eq!(bad.get("audio.output"), Ok(Value::Text("default".into())));
        assert_eq!(w.len(), 1);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn load_and_save_files() {
        let dir = std::env::temp_dir().join(format!("ocw-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("nested/settings.toml");
        let (mut s, w) = Settings::load(&path).unwrap();
        assert!(w.is_empty());
        s.set("display.units", "imperial").unwrap();
        s.save(&path).unwrap();
        let (again, _) = Settings::load(&path).unwrap();
        assert_eq!(
            again.get("display.units"),
            Ok(Value::Text("imperial".into()))
        );
        std::fs::write(&path, "not toml [").unwrap();
        assert!(Settings::load(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
