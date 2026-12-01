//! The dedicated echo test (spec 7.1.14 *Echo test page*): what the
//! microphone picks up, measured and drawn so speaking visibly moves it,
//! a local *record and play back*, and a test over the voice server's
//! Echo bot with the round trip measured.
//!
//! Pure (no threads, clock or devices; builds for wasm): the apps hand in
//! the microphone's samples (any rate, mono, −1 … 1) and the time, and
//! read back what to show and what to play.
//!
//! - [`LevelMeter`]: the RMS level in dBFS over [`RMS_WINDOW_S`] (the bar
//!   rises at once and falls by [`LEVEL_FALL_DB_S`]), the peak with a
//!   hold marker ([`PEAK_HOLD_S`], then falling by [`PEAK_DECAY_DB_S`])
//!   and the clip lamp (a sample at [`CLIP_LEVEL`] or above, lit for
//!   [`CLIP_HOLD_S`]);
//! - [`Waveform`]: the last [`WAVE_SECONDS`] as [`WAVE_COLUMNS`] columns
//!   of (min, max), scrolling; [`downsample`] for a whole clip;
//! - [`Gate`]: the voice-activity threshold (setting `voice.gate_db`,
//!   [`DEFAULT_GATE_DB`]) with a hysteresis and a hang time: the
//!   *speaking* lamp;
//! - [`Envelope`] and [`estimate_delay`]: the round trip of the server
//!   test, by correlating the envelope that was said with the one that
//!   came back;
//! - [`EchoTest`]: the page's state machine (live meter, recording,
//!   playback, the server test) and its warnings ([`Warning`]).

use std::collections::VecDeque;

/// The lowest level the meters know (digital silence reads this).
pub const FLOOR_DB: f32 = -100.0;
/// The meter's scale: from here to 0 dBFS.
pub const METER_MIN_DB: f32 = -60.0;
/// The green range of the meter: speech belongs here.
pub const GREEN_LOW_DB: f32 = -30.0;
pub const GREEN_HIGH_DB: f32 = -6.0;
/// A sample this loud (or louder) clipped (−0.04 dBFS).
pub const CLIP_LEVEL: f32 = 0.995;
/// The clip lamp stays lit this long after the last clipped sample (s).
pub const CLIP_HOLD_S: f64 = 2.0;
/// The peak marker holds this long (s) …
pub const PEAK_HOLD_S: f64 = 1.5;
/// … then falls this fast (dB per s).
pub const PEAK_DECAY_DB_S: f32 = 20.0;
/// The RMS window (s).
pub const RMS_WINDOW_S: f64 = 0.05;
/// The level bar falls at most this fast (dB per s); it rises at once.
pub const LEVEL_FALL_DB_S: f32 = 30.0;
/// The waveform shows this long (s) …
pub const WAVE_SECONDS: f32 = 4.0;
/// … in this many columns.
pub const WAVE_COLUMNS: usize = 240;
/// *Record and play back* records this long (s).
pub const RECORD_S: f32 = 5.0;
/// The voice threshold (dBFS): its default and range.
pub const DEFAULT_GATE_DB: i64 = -45;
pub const MIN_GATE_DB: i64 = -70;
pub const MAX_GATE_DB: i64 = -10;
/// The gate closes this far below the threshold (dB) …
pub const GATE_HYSTERESIS_DB: f32 = 3.0;
/// … after this long below it (s).
pub const GATE_HANG_S: f64 = 0.3;
/// Below this the microphone counts as silent (dBFS) …
pub const SILENCE_DB: f32 = -60.0;
/// … and this long silent (or without any samples) is "no input" (s).
pub const NO_INPUT_S: f64 = 3.0;
/// "Too quiet": the loudest level of this long (s) stayed under the
/// green range.
pub const QUIET_WINDOW_S: f64 = 5.0;
/// The envelope's bin (s): the round trip's resolution.
pub const ENVELOPE_BIN_S: f64 = 0.01;
/// The longest round trip looked for (s): the longest echo delay (3 s,
/// `ocw_voice::echo`) and the network.
pub const MAX_ROUND_TRIP_S: f64 = 3.5;
/// The envelopes kept for the estimate (s).
pub const ENVELOPE_KEEP_S: f64 = 8.0;
/// A correlation this good (or better) is a measured round trip.
pub const MIN_CORRELATION: f32 = 0.7;

/// A linear amplitude (0 … 1) in dBFS ([`FLOOR_DB`] for silence).
pub fn dbfs(x: f32) -> f32 {
    if !x.is_finite() || x <= 1e-5 {
        FLOOR_DB
    } else {
        (20.0 * x.log10()).max(FLOOR_DB)
    }
}

/// The RMS of a block (0 for an empty one).
pub fn rms(block: &[f32]) -> f32 {
    if block.is_empty() {
        return 0.0;
    }
    (block.iter().map(|s| s * s).sum::<f32>() / block.len() as f32).sqrt()
}

/// Where a level lies on the meter (0 at [`METER_MIN_DB`], 1 at 0 dBFS).
pub fn meter_fraction(db: f32) -> f32 {
    ((db - METER_MIN_DB) / -METER_MIN_DB).clamp(0.0, 1.0)
}

/// The meter's range a level is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// Under the green range (quiet).
    Low,
    Green,
    /// Over it (near clipping).
    Hot,
}

pub fn zone(db: f32) -> Zone {
    if db < GREEN_LOW_DB {
        Zone::Low
    } else if db <= GREEN_HIGH_DB {
        Zone::Green
    } else {
        Zone::Hot
    }
}

/// Clamps a voice threshold to [`MIN_GATE_DB`] … [`MAX_GATE_DB`].
pub fn clamp_gate(db: i64) -> i64 {
    db.clamp(MIN_GATE_DB, MAX_GATE_DB)
}

// ------------------------------------------------------------ the meter

/// The level meter of one signal (see the module docs). Its clock is the
/// stream's: samples in / rate.
#[derive(Debug, Clone)]
pub struct LevelMeter {
    rate: u32,
    /// Sum of squares and count of each 10 ms block of the RMS window.
    window: VecDeque<(f32, usize)>,
    /// The part of a 10 ms block not complete yet.
    pending: Vec<f32>,
    t: f64,
    level_db: f32,
    rms_db: f32,
    peak_db: f32,
    hold_db: f32,
    hold_t: f64,
    clip_t: Option<f64>,
    clips: u64,
}

impl Default for LevelMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl LevelMeter {
    pub fn new() -> Self {
        Self {
            rate: 48_000,
            window: VecDeque::new(),
            pending: Vec::new(),
            t: 0.0,
            level_db: FLOOR_DB,
            rms_db: FLOOR_DB,
            peak_db: FLOOR_DB,
            hold_db: FLOOR_DB,
            hold_t: 0.0,
            clip_t: None,
            clips: 0,
        }
    }

    fn block_len(&self) -> usize {
        (self.rate as usize / 100).max(1)
    }

    /// Samples at `rate` (a new rate starts the meter again).
    pub fn push(&mut self, samples: &[f32], rate: u32) {
        let rate = rate.max(1);
        if rate != self.rate {
            *self = Self {
                rate,
                ..Self::new()
            };
        }
        let n = self.block_len();
        let mut rest = samples;
        while !rest.is_empty() {
            let take = (n - self.pending.len()).min(rest.len());
            self.pending.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if self.pending.len() == n {
                let block = std::mem::take(&mut self.pending);
                self.block(&block);
                self.pending = block;
                self.pending.clear();
            }
        }
    }

    fn block(&mut self, block: &[f32]) {
        let dt = block.len() as f64 / f64::from(self.rate);
        self.t += dt;
        let sq: f32 = block.iter().map(|s| s * s).sum();
        self.window.push_back((sq, block.len()));
        let keep = ((RMS_WINDOW_S / dt).round() as usize).max(1);
        while self.window.len() > keep {
            self.window.pop_front();
        }
        let (s, c) = self
            .window
            .iter()
            .fold((0.0, 0), |(s, c), (a, b)| (s + a, c + b));
        self.rms_db = dbfs((s / c.max(1) as f32).sqrt());
        self.level_db = self
            .rms_db
            .max(self.level_db - LEVEL_FALL_DB_S * dt as f32)
            .max(FLOOR_DB);
        let peak = block.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        self.peak_db = dbfs(peak);
        if peak >= CLIP_LEVEL {
            self.clip_t = Some(self.t);
            self.clips += 1;
        }
        if self.peak_db >= self.hold_db {
            self.hold_db = self.peak_db;
            self.hold_t = self.t;
        } else if self.t - self.hold_t > PEAK_HOLD_S {
            self.hold_db = (self.hold_db - PEAK_DECAY_DB_S * dt as f32)
                .max(self.peak_db)
                .max(FLOOR_DB);
        }
    }

    /// The bar (dBFS): the RMS, rising at once, falling slowly.
    pub fn level_db(&self) -> f32 {
        self.level_db
    }

    /// The RMS of the last [`RMS_WINDOW_S`] (dBFS).
    pub fn rms_db(&self) -> f32 {
        self.rms_db
    }

    /// The last 10 ms's peak (dBFS).
    pub fn peak_db(&self) -> f32 {
        self.peak_db
    }

    /// The peak-hold marker (dBFS).
    pub fn hold_db(&self) -> f32 {
        self.hold_db
    }

    /// The clip lamp: a clipped sample in the last [`CLIP_HOLD_S`].
    pub fn clipping(&self) -> bool {
        self.clip_t.is_some_and(|t| self.t - t < CLIP_HOLD_S)
    }

    /// 10 ms blocks that clipped so far.
    pub fn clips(&self) -> u64 {
        self.clips
    }

    /// The stream time (s).
    pub fn time(&self) -> f64 {
        self.t
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }
}

// ------------------------------------------------------------ waveform

/// The scrolling waveform: the last [`WAVE_SECONDS`] as columns of
/// (min, max).
#[derive(Debug, Clone)]
pub struct Waveform {
    seconds: f32,
    n: usize,
    rate: u32,
    cols: VecDeque<(f32, f32)>,
    acc: (f32, f32, usize),
}

impl Default for Waveform {
    fn default() -> Self {
        Self::new(WAVE_SECONDS, WAVE_COLUMNS)
    }
}

impl Waveform {
    pub fn new(seconds: f32, columns: usize) -> Self {
        Self {
            seconds,
            n: columns.max(1),
            rate: 48_000,
            cols: VecDeque::new(),
            acc: (0.0, 0.0, 0),
        }
    }

    /// Samples per column at the current rate.
    pub fn per_column(&self) -> usize {
        ((self.seconds * self.rate as f32 / self.n as f32).round() as usize).max(1)
    }

    pub fn push(&mut self, samples: &[f32], rate: u32) {
        let rate = rate.max(1);
        if rate != self.rate {
            self.rate = rate;
            self.clear();
        }
        let per = self.per_column();
        for &s in samples {
            let (lo, hi, k) = &mut self.acc;
            if *k == 0 {
                (*lo, *hi) = (s, s);
            } else {
                *lo = lo.min(s);
                *hi = hi.max(s);
            }
            *k += 1;
            if *k == per {
                self.cols.push_back((*lo, *hi));
                *k = 0;
                if self.cols.len() > self.n {
                    self.cols.pop_front();
                }
            }
        }
    }

    pub fn clear(&mut self) {
        self.cols.clear();
        self.acc = (0.0, 0.0, 0);
    }

    /// The columns, oldest first, always [`Self::len`] of them (silence
    /// before the first sample).
    pub fn columns(&self) -> Vec<(f32, f32)> {
        let mut out = vec![(0.0, 0.0); self.n - self.cols.len()];
        out.extend(self.cols.iter().copied());
        out
    }

    pub fn len(&self) -> usize {
        self.n
    }

    pub fn is_empty(&self) -> bool {
        self.cols.is_empty()
    }
}

/// A whole clip as `columns` columns of (min, max); every sample is in
/// exactly one column (the last ones may hold fewer).
pub fn downsample(samples: &[f32], columns: usize) -> Vec<(f32, f32)> {
    let columns = columns.max(1);
    if samples.is_empty() {
        return vec![(0.0, 0.0); columns];
    }
    (0..columns)
        .map(|c| {
            let a = c * samples.len() / columns;
            let b = ((c + 1) * samples.len() / columns)
                .max(a + 1)
                .min(samples.len());
            samples[a.min(samples.len() - 1)..b]
                .iter()
                .fold((f32::MAX, f32::MIN), |(lo, hi), &s| (lo.min(s), hi.max(s)))
        })
        .collect()
}

// ------------------------------------------------------------ the gate

/// The voice-activity gate: open at the threshold, closed again
/// [`GATE_HANG_S`] after the level fell [`GATE_HYSTERESIS_DB`] below it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gate {
    pub threshold_db: f32,
    open: bool,
    below_since: Option<f64>,
}

impl Default for Gate {
    fn default() -> Self {
        Self::new(DEFAULT_GATE_DB as f32)
    }
}

impl Gate {
    pub fn new(threshold_db: f32) -> Self {
        Self {
            threshold_db,
            open: false,
            below_since: None,
        }
    }

    /// The level at time `t` (s); whether the gate is open.
    pub fn update(&mut self, level_db: f32, t: f64) -> bool {
        if level_db >= self.threshold_db {
            self.open = true;
            self.below_since = None;
        } else if self.open {
            if level_db < self.threshold_db - GATE_HYSTERESIS_DB {
                let since = *self.below_since.get_or_insert(t);
                if t - since >= GATE_HANG_S {
                    self.open = false;
                    self.below_since = None;
                }
            } else {
                self.below_since = None;
            }
        }
        self.open
    }

    pub fn open(&self) -> bool {
        self.open
    }
}

// ------------------------------------------------------------ round trip

/// A signal's envelope on the wall clock: the RMS of each
/// [`ENVELOPE_BIN_S`], the first bin starting at [`Self::start_s`]. Blocks
/// are placed by their count of samples; a gap in the delivery (more wall
/// time than samples, e.g. a stalled stream) is filled with silence, so
/// two envelopes stay comparable on one clock.
#[derive(Debug, Clone, Default)]
pub struct Envelope {
    start_s: Option<f64>,
    bins: VecDeque<f32>,
    acc: (f32, usize),
    rate: u32,
}

impl Envelope {
    fn bin_len(&self) -> usize {
        ((f64::from(self.rate) * ENVELOPE_BIN_S).round() as usize).max(1)
    }

    fn keep(&self) -> usize {
        (ENVELOPE_KEEP_S / ENVELOPE_BIN_S) as usize
    }

    /// The end of what was placed (s).
    fn end_s(&self) -> Option<f64> {
        let n = self.bins.len() as f64 * self.bin_len() as f64 + self.acc.1 as f64;
        self.start_s.map(|s| s + n / f64::from(self.rate.max(1)))
    }

    fn push_bin(&mut self, v: f32) {
        self.bins.push_back(v);
        if self.bins.len() > self.keep() {
            self.bins.pop_front();
            if let Some(s) = &mut self.start_s {
                *s += ENVELOPE_BIN_S;
            }
        }
    }

    /// A block whose last sample arrived at `now_s`.
    pub fn push(&mut self, samples: &[f32], rate: u32, now_s: f64) {
        if samples.is_empty() {
            return;
        }
        let rate = rate.max(1);
        if rate != self.rate {
            *self = Self {
                rate,
                ..Self::default()
            };
        }
        let dur = samples.len() as f64 / f64::from(rate);
        match self.end_s() {
            None => self.start_s = Some(now_s - dur),
            Some(end) => {
                // A gap in the delivery: silence for it.
                let gap = now_s - dur - end;
                if gap > 0.1 {
                    let bins = (gap / ENVELOPE_BIN_S).round() as usize;
                    self.acc = (0.0, 0);
                    for _ in 0..bins.min(self.keep()) {
                        self.push_bin(0.0);
                    }
                }
            }
        }
        let n = self.bin_len();
        for &s in samples {
            self.acc.0 += s * s;
            self.acc.1 += 1;
            if self.acc.1 == n {
                let v = (self.acc.0 / n as f32).sqrt();
                self.acc = (0.0, 0);
                self.push_bin(v);
            }
        }
    }

    pub fn start_s(&self) -> Option<f64> {
        self.start_s
    }

    pub fn bins(&self) -> &VecDeque<f32> {
        &self.bins
    }

    pub fn clear(&mut self) {
        *self = Self {
            rate: self.rate,
            ..Self::default()
        };
    }
}

/// A measured round trip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoundTrip {
    /// From saying to hearing it back (s).
    pub delay_s: f64,
    /// The envelopes' correlation at that delay (0 … 1).
    pub score: f32,
}

/// The delay (in bins, 0 … `max_lag`) at which `returned` best matches
/// `sent` (both on one clock, bin 0 at the same time), and the Pearson
/// correlation there. `None` when nothing was said (no variation in
/// `sent`), nothing came back, or no lag correlates by
/// [`MIN_CORRELATION`].
pub fn estimate_delay(sent: &[f32], returned: &[f32], max_lag: usize) -> Option<(usize, f32)> {
    // At least 1.5 s side by side: a shorter overlap at a long lag
    // correlates by chance (an unrelated signal passed 0.7 at 3.5 s).
    let min_overlap = 150;
    let mut best: Option<(usize, f32)> = None;
    for lag in 0..=max_lag {
        if lag >= returned.len() {
            break;
        }
        let n = sent.len().min(returned.len() - lag);
        if n < min_overlap {
            break;
        }
        let a = &sent[..n];
        let b = &returned[lag..lag + n];
        let (ma, mb) = (
            a.iter().sum::<f32>() / n as f32,
            b.iter().sum::<f32>() / n as f32,
        );
        let (mut sab, mut saa, mut sbb) = (0.0f32, 0.0f32, 0.0f32);
        for (x, y) in a.iter().zip(b) {
            let (dx, dy) = (x - ma, y - mb);
            sab += dx * dy;
            saa += dx * dx;
            sbb += dy * dy;
        }
        // Nothing said, or nothing came back.
        if saa < 1e-8 || sbb < 1e-8 {
            continue;
        }
        let r = sab / (saa * sbb).sqrt();
        if best.is_none_or(|(_, b)| r > b) {
            best = Some((lag, r));
        }
    }
    best.filter(|(_, r)| *r >= MIN_CORRELATION)
}

/// The round trip between what was said (`sent`) and what came back,
/// both envelopes on the wall clock.
pub fn round_trip(sent: &Envelope, returned: &Envelope) -> Option<RoundTrip> {
    let (s0, r0) = (sent.start_s()?, returned.start_s()?);
    // Bring both to the later start.
    let start = s0.max(r0);
    let skip = |e0: f64| ((start - e0) / ENVELOPE_BIN_S).round().max(0.0) as usize;
    let a: Vec<f32> = sent.bins().iter().skip(skip(s0)).copied().collect();
    let b: Vec<f32> = returned.bins().iter().skip(skip(r0)).copied().collect();
    let max_lag = (MAX_ROUND_TRIP_S / ENVELOPE_BIN_S) as usize;
    let (lag, score) = estimate_delay(&a, &b, max_lag)?;
    Some(RoundTrip {
        delay_s: lag as f64 * ENVELOPE_BIN_S,
        score,
    })
}

// ------------------------------------------------------------ the page

/// What the page warns about (the most important one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    /// No samples, or silence, for [`NO_INPUT_S`].
    NoInput,
    /// A sample clipped in the last [`CLIP_HOLD_S`].
    Clipping,
    /// The loudest of the last [`QUIET_WINDOW_S`] stayed under the green
    /// range.
    TooQuiet,
}

impl Warning {
    pub fn text(self) -> &'static str {
        match self {
            Self::NoInput => {
                "No input: the microphone sends silence - is it muted, or the wrong device?"
            }
            Self::Clipping => {
                "Clipping: too loud - turn the microphone's input level down or move it away"
            }
            Self::TooQuiet => {
                "Too quiet: speak closer to the microphone or turn its input level up"
            }
        }
    }
}

/// What the page is doing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    /// The live meter.
    Live,
    /// Recording (since, s).
    Recording { since: f64 },
    /// Playing the recording back (since, s).
    Playing { since: f64 },
    /// Talking to the server's Echo bot.
    Server { since: f64 },
}

/// A clip to play.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub samples: Vec<f32>,
    pub rate: u32,
}

/// The page's state (see the module docs). Times are the app's clock (s).
#[derive(Debug, Clone)]
pub struct EchoTest {
    pub input: LevelMeter,
    pub input_wave: Waveform,
    pub gate: Gate,
    /// The playback or the returned echo.
    pub output: LevelMeter,
    pub output_wave: Waveform,
    mode: Mode,
    recording: Vec<f32>,
    rec_rate: u32,
    /// The clip being played (for the output meter) and how far.
    playing: Option<(Clip, usize)>,
    to_play: Option<Clip>,
    sent: Envelope,
    returned: Envelope,
    round_trip: Option<RoundTrip>,
    estimated_at: f64,
    started_s: Option<f64>,
    last_input_s: Option<f64>,
    /// The loudest RMS of each half second (time, dBFS), the last few s.
    loudness: VecDeque<(f64, f32)>,
}

impl Default for EchoTest {
    fn default() -> Self {
        Self::new(DEFAULT_GATE_DB as f32)
    }
}

impl EchoTest {
    pub fn new(gate_db: f32) -> Self {
        Self {
            input: LevelMeter::new(),
            input_wave: Waveform::default(),
            gate: Gate::new(gate_db),
            output: LevelMeter::new(),
            output_wave: Waveform::default(),
            mode: Mode::Live,
            recording: Vec::new(),
            rec_rate: 48_000,
            playing: None,
            to_play: None,
            sent: Envelope::default(),
            returned: Envelope::default(),
            round_trip: None,
            estimated_at: 0.0,
            started_s: None,
            last_input_s: None,
            loudness: VecDeque::new(),
        }
    }

    /// The page opened (or the device changed): everything from the start.
    pub fn start(&mut self, now_s: f64) {
        *self = Self {
            started_s: Some(now_s),
            ..Self::new(self.gate.threshold_db)
        };
    }

    pub fn started(&self) -> bool {
        self.started_s.is_some()
    }

    pub fn set_gate_db(&mut self, db: f32) {
        self.gate.threshold_db = db;
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Microphone samples (mono, −1 … 1) at `rate`, the last one at `now_s`.
    pub fn push_input(&mut self, samples: &[f32], rate: u32, now_s: f64) {
        if samples.is_empty() {
            return;
        }
        self.last_input_s = Some(now_s);
        self.input.push(samples, rate);
        self.input_wave.push(samples, rate);
        self.gate.update(self.input.rms_db(), self.input.time());
        let half = (now_s * 2.0).floor() / 2.0;
        match self.loudness.back_mut() {
            Some((t, db)) if *t == half => *db = db.max(self.input.rms_db()),
            _ => self.loudness.push_back((half, self.input.rms_db())),
        }
        while self
            .loudness
            .front()
            .is_some_and(|(t, _)| now_s - t > QUIET_WINDOW_S + 0.5)
        {
            self.loudness.pop_front();
        }
        match self.mode {
            Mode::Recording { .. } => {
                if rate != self.rec_rate {
                    self.recording.clear();
                    self.rec_rate = rate;
                }
                let want = (RECORD_S * rate as f32) as usize;
                let take = (want - self.recording.len().min(want)).min(samples.len());
                self.recording.extend_from_slice(&samples[..take]);
            }
            Mode::Server { .. } => self.sent.push(samples, rate, now_s),
            _ => {}
        }
    }

    /// The returned echo of the server test (mono, −1 … 1), the last
    /// sample at `now_s`.
    pub fn push_returned(&mut self, samples: &[f32], rate: u32, now_s: f64) {
        if !matches!(self.mode, Mode::Server { .. }) || samples.is_empty() {
            return;
        }
        self.output.push(samples, rate);
        self.output_wave.push(samples, rate);
        self.returned.push(samples, rate, now_s);
    }

    /// *Record and play back*: records [`RECORD_S`], then plays it.
    pub fn record(&mut self, now_s: f64) {
        self.reset_output();
        self.recording.clear();
        self.mode = Mode::Recording { since: now_s };
    }

    /// The server test on (the app talks to the Echo bot) or off.
    pub fn server(&mut self, on: bool, now_s: f64) {
        self.reset_output();
        self.mode = if on {
            Mode::Server { since: now_s }
        } else {
            Mode::Live
        };
    }

    /// Back to the live meter (stops a recording or a playback; the app
    /// stops its playback when [`Self::playing`] turns false).
    pub fn stop(&mut self) {
        self.mode = Mode::Live;
        self.playing = None;
        self.to_play = None;
    }

    fn reset_output(&mut self) {
        self.output = LevelMeter::new();
        self.output_wave.clear();
        self.playing = None;
        self.to_play = None;
        self.sent.clear();
        self.returned.clear();
        self.round_trip = None;
    }

    /// Advances the recording and the playback to `now_s`.
    pub fn tick(&mut self, now_s: f64) {
        match self.mode {
            Mode::Recording { .. }
                if self.recording.len() >= (RECORD_S * self.rec_rate as f32) as usize =>
            {
                let clip = Clip {
                    samples: std::mem::take(&mut self.recording),
                    rate: self.rec_rate,
                };
                self.output_wave.clear();
                self.to_play = Some(clip.clone());
                self.playing = Some((clip, 0));
                self.mode = Mode::Playing { since: now_s };
            }
            Mode::Playing { since } => {
                let Some((clip, pos)) = &mut self.playing else {
                    self.mode = Mode::Live;
                    return;
                };
                let to = (((now_s - since).max(0.0) * f64::from(clip.rate)) as usize)
                    .min(clip.samples.len());
                if to > *pos {
                    let part = &clip.samples[*pos..to];
                    self.output.push(part, clip.rate);
                    self.output_wave.push(part, clip.rate);
                    *pos = to;
                }
                if *pos >= clip.samples.len() {
                    self.playing = None;
                    self.mode = Mode::Live;
                }
            }
            Mode::Server { .. } if now_s - self.estimated_at >= 0.5 => {
                self.estimated_at = now_s;
                if let Some(r) = round_trip(&self.sent, &self.returned) {
                    self.round_trip = Some(r);
                }
            }
            _ => {}
        }
    }

    /// The clip to start playing now (once).
    pub fn take_play(&mut self) -> Option<Clip> {
        self.to_play.take()
    }

    /// A playback is running (the app stops its own when this is false).
    pub fn playing(&self) -> bool {
        matches!(self.mode, Mode::Playing { .. })
    }

    /// How far the recording or the playback is (0 … 1).
    pub fn progress(&self, now_s: f64) -> f32 {
        match self.mode {
            Mode::Recording { .. } => {
                self.recording.len() as f32 / (RECORD_S * self.rec_rate as f32).max(1.0)
            }
            Mode::Playing { since } => ((now_s - since) as f32 / RECORD_S).clamp(0.0, 1.0),
            _ => 0.0,
        }
    }

    /// The server test's measured round trip.
    pub fn round_trip(&self) -> Option<RoundTrip> {
        self.round_trip
    }

    /// The voice gate is open: the *speaking* lamp.
    pub fn speaking(&self) -> bool {
        self.gate.open()
    }

    /// The warning to show now, if any.
    pub fn warning(&self, now_s: f64) -> Option<Warning> {
        let since = now_s - self.started_s?;
        let quiet_for = |secs: f64| {
            self.loudness
                .iter()
                .filter(|(t, _)| now_s - t <= secs)
                .fold(FLOOR_DB, |m, (_, db)| m.max(*db))
        };
        let no_samples = self.last_input_s.is_none_or(|t| now_s - t >= NO_INPUT_S);
        if since >= NO_INPUT_S && (no_samples || quiet_for(NO_INPUT_S) < SILENCE_DB) {
            return Some(Warning::NoInput);
        }
        if self.input.clipping() {
            return Some(Warning::Clipping);
        }
        if since >= QUIET_WINDOW_S && quiet_for(QUIET_WINDOW_S) < GREEN_LOW_DB {
            return Some(Warning::TooQuiet);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn sine(amp: f32, hz: f32, secs: f32, rate: u32) -> Vec<f32> {
        (0..(secs * rate as f32) as usize)
            .map(|i| amp * (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin())
            .collect()
    }

    #[test]
    fn dbfs_of_known_levels() {
        assert_eq!(dbfs(1.0), 0.0);
        assert!((dbfs(0.5) + 6.0206).abs() < 1e-3);
        assert!((dbfs(0.1) + 20.0).abs() < 1e-4);
        assert_eq!(dbfs(0.0), FLOOR_DB);
        assert_eq!(dbfs(f32::NAN), FLOOR_DB);
        // A full-scale sine's RMS is −3.01 dBFS.
        let s = sine(1.0, 1000.0, 0.1, RATE);
        assert!((dbfs(rms(&s)) + 3.0103).abs() < 0.01, "{}", dbfs(rms(&s)));
        assert_eq!(rms(&[]), 0.0);
        assert_eq!(meter_fraction(-60.0), 0.0);
        assert_eq!(meter_fraction(0.0), 1.0);
        assert_eq!(meter_fraction(-30.0), 0.5);
        assert_eq!(meter_fraction(-90.0), 0.0);
        assert_eq!(zone(-40.0), Zone::Low);
        assert_eq!(zone(-20.0), Zone::Green);
        assert_eq!(zone(-3.0), Zone::Hot);
    }

    #[test]
    fn the_meter_reads_the_rms_in_dbfs_at_any_rate_and_block_size() {
        for rate in [16_000, 44_100, 48_000] {
            let mut m = LevelMeter::new();
            // −20 dBFS RMS: a sine of amplitude 0.1·√2.
            let s = sine(0.1 * 2f32.sqrt(), 440.0, 0.5, rate);
            for chunk in s.chunks(333) {
                m.push(chunk, rate);
            }
            assert!((m.rms_db() + 20.0).abs() < 0.3, "{rate}: {}", m.rms_db());
            assert!((m.level_db() + 20.0).abs() < 0.3);
            assert!((m.peak_db() + 17.0).abs() < 0.3, "peak {}", m.peak_db());
            assert!(!m.clipping());
            assert!((m.time() - 0.5).abs() < 0.011);
            assert_eq!(m.rate(), rate);
        }
    }

    #[test]
    fn the_bar_rises_at_once_and_falls_slowly() {
        let mut m = LevelMeter::new();
        m.push(&sine(0.5, 300.0, 0.2, RATE), RATE);
        let loud = m.level_db();
        assert!(loud > -10.0, "{loud}");
        // Silence: the RMS drops at once, the bar by 30 dB/s.
        m.push(&vec![0.0; RATE as usize / 10], RATE);
        assert_eq!(m.rms_db(), FLOOR_DB);
        assert!(
            (m.level_db() - (loud - 3.0)).abs() < 1.5,
            "{} after 0.1 s",
            m.level_db()
        );
        m.push(&vec![0.0; RATE as usize * 4], RATE);
        assert_eq!(m.level_db(), FLOOR_DB);
    }

    #[test]
    fn peak_hold_holds_then_decays() {
        let mut m = LevelMeter::new();
        m.push(&sine(0.5, 300.0, 0.1, RATE), RATE);
        let held = m.hold_db();
        assert!((held + 6.02).abs() < 0.1, "{held}");
        // Quiet for the hold time: the marker stays.
        m.push(&sine(0.01, 300.0, PEAK_HOLD_S as f32 - 0.05, RATE), RATE);
        assert_eq!(m.hold_db(), held);
        assert!(m.peak_db() < -39.0);
        // Then it falls 20 dB/s, down to the peak at most.
        m.push(&sine(0.01, 300.0, 0.55, RATE), RATE);
        let fell = held - m.hold_db();
        assert!((fell - 10.0).abs() < 1.0, "fell {fell} dB in 0.5 s");
        m.push(&sine(0.01, 300.0, 5.0, RATE), RATE);
        assert!((m.hold_db() - m.peak_db()).abs() < 0.5, "rests on the peak");
        // A louder peak takes it up at once.
        m.push(&sine(0.9, 300.0, 0.05, RATE), RATE);
        assert!((m.hold_db() + 0.92).abs() < 0.1, "{}", m.hold_db());
    }

    #[test]
    fn clipping_lights_the_lamp_for_two_seconds() {
        let mut m = LevelMeter::new();
        m.push(&sine(0.98, 300.0, 0.5, RATE), RATE);
        assert!(!m.clipping(), "0.98 is loud but not clipped");
        let mut s = sine(0.5, 300.0, 0.1, RATE);
        s[100] = 1.0;
        s[2000] = -1.0;
        m.push(&s, RATE);
        assert!(m.clipping());
        assert_eq!(m.clips(), 2, "two 10 ms blocks clipped");
        m.push(&vec![0.0; (1.8 * RATE as f32) as usize], RATE);
        assert!(m.clipping(), "still lit");
        m.push(&vec![0.0; RATE as usize / 4], RATE);
        assert!(!m.clipping(), "off after 2 s");
    }

    #[test]
    fn the_waveform_keeps_the_last_seconds_as_min_max_columns() {
        let mut w = Waveform::new(4.0, 200);
        assert_eq!(w.per_column(), 960);
        assert_eq!(w.columns(), vec![(0.0, 0.0); 200], "silence before");
        // 1 s loud, then 1 s quiet.
        w.push(&sine(0.8, 50.0, 1.0, RATE), RATE);
        w.push(&sine(0.1, 50.0, 1.0, RATE), RATE);
        let c = w.columns();
        assert_eq!(c.len(), 200);
        assert!(
            c[..100].iter().all(|&x| x == (0.0, 0.0)),
            "the first 2 s empty"
        );
        // A 50 Hz sine: every 20 ms column holds a whole period.
        for &(lo, hi) in &c[100..150] {
            assert!(
                (hi - 0.8).abs() < 0.01 && (lo + 0.8).abs() < 0.01,
                "{lo} {hi}"
            );
        }
        for &(lo, hi) in &c[150..200] {
            assert!((hi - 0.1).abs() < 0.01 && (lo + 0.1).abs() < 0.01);
        }
        // It scrolls: 4 s more and only the newest stays.
        w.push(&vec![0.0; RATE as usize * 4], RATE);
        assert!(w.columns().iter().all(|&x| x == (0.0, 0.0)));
        // A new rate starts again.
        w.push(&[0.5; 10], 16_000);
        assert_eq!(w.per_column(), 320);
    }

    #[test]
    fn downsampling_covers_every_sample_once() {
        let s: Vec<f32> = (0..1000).map(|i| i as f32 / 1000.0).collect();
        let d = downsample(&s, 10);
        assert_eq!(d.len(), 10);
        for (c, &(lo, hi)) in d.iter().enumerate() {
            assert_eq!(lo, (c * 100) as f32 / 1000.0);
            assert_eq!(hi, (c * 100 + 99) as f32 / 1000.0);
        }
        // More columns than samples: each sample still shows.
        let d = downsample(&[0.5, -0.5], 4);
        assert_eq!(d.len(), 4);
        assert!(d.iter().any(|&(_, hi)| hi == 0.5));
        assert!(d.iter().any(|&(lo, _)| lo == -0.5));
        // A single spike is never lost.
        let mut spike = vec![0.0; 48_000];
        spike[12_345] = -0.9;
        let d = downsample(&spike, 240);
        assert_eq!(d.iter().filter(|&&(lo, _)| lo == -0.9).count(), 1);
        assert_eq!(downsample(&[], 3), vec![(0.0, 0.0); 3]);
    }

    #[test]
    fn the_gate_opens_at_the_threshold_and_hangs_on() {
        let mut g = Gate::new(-45.0);
        assert!(!g.update(-50.0, 0.0));
        assert!(g.update(-45.0, 0.1), "at the threshold");
        // Just under it (inside the hysteresis): stays open.
        assert!(g.update(-46.0, 0.2));
        assert!(g.update(-47.0, 2.0));
        // Well under it: open for the hang time, then closed.
        assert!(g.update(-60.0, 2.1));
        assert!(g.update(-60.0, 2.3));
        assert!(!g.update(-60.0, 2.41));
        // A word in between keeps it open.
        let mut g = Gate::new(-30.0);
        g.update(-20.0, 0.0);
        g.update(-50.0, 0.1);
        g.update(-25.0, 0.3);
        assert!(g.update(-50.0, 0.5), "the hang starts again");
        assert_eq!(clamp_gate(-100), MIN_GATE_DB);
        assert_eq!(clamp_gate(0), MAX_GATE_DB);
        assert_eq!(clamp_gate(DEFAULT_GATE_DB), -45);
    }

    /// Syllables: bursts of a tone with pauses of varying length.
    fn speech(secs: f32, rate: u32, seed: u32) -> Vec<f32> {
        let mut out = Vec::new();
        let mut x = seed.wrapping_mul(2_654_435_761).max(1);
        let mut rnd = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x % 1000) as f32 / 1000.0
        };
        while out.len() < (secs * rate as f32) as usize {
            let on = 0.08 + 0.25 * rnd();
            let off = 0.05 + 0.3 * rnd();
            let amp = 0.2 + 0.5 * rnd();
            out.extend(sine(amp, 180.0 + 200.0 * rnd(), on, rate));
            out.extend(vec![0.0; (off * rate as f32) as usize]);
        }
        out.truncate((secs * rate as f32) as usize);
        out
    }

    #[test]
    fn the_round_trip_is_found_by_correlating_the_envelopes() {
        for (delay_ms, rate) in [(120u32, 48_000u32), (412, 48_000), (900, 44_100)] {
            let said = speech(6.0, rate, delay_ms);
            let d = (delay_ms as f32 / 1000.0 * rate as f32) as usize;
            // Back delayed, quieter, with a little noise.
            let back: Vec<f32> = (0..said.len())
                .map(|i| {
                    let s = if i >= d { said[i - d] * 0.4 } else { 0.0 };
                    s + 0.002 * ((i * 7919 % 13) as f32 / 13.0 - 0.5)
                })
                .collect();
            let (mut sent, mut ret) = (Envelope::default(), Envelope::default());
            // Delivered in blocks of 20 ms, both from t = 10 s on one clock.
            let block = (rate / 50) as usize;
            for (k, (a, b)) in said.chunks(block).zip(back.chunks(block)).enumerate() {
                let t = 10.0 + (k + 1) as f64 * 0.02;
                sent.push(a, rate, t);
                ret.push(b, rate, t);
            }
            let r = round_trip(&sent, &ret).expect("measured");
            assert!(
                (r.delay_s * 1000.0 - f64::from(delay_ms)).abs() <= 15.0,
                "{delay_ms} ms: got {} ms",
                r.delay_s * 1000.0
            );
            assert!(r.score > 0.8, "{}", r.score);
        }
    }

    #[test]
    fn the_round_trip_needs_speech_and_an_echo() {
        let said = speech(4.0, RATE, 7);
        let mut sent = Envelope::default();
        let mut silent = Envelope::default();
        let mut other = Envelope::default();
        let unrelated = speech(4.0, RATE, 99);
        for (k, (a, b)) in said.chunks(960).zip(unrelated.chunks(960)).enumerate() {
            let t = (k + 1) as f64 * 0.02;
            sent.push(a, RATE, t);
            silent.push(&vec![0.0; a.len()], RATE, t);
            other.push(b, RATE, t);
        }
        assert_eq!(round_trip(&sent, &silent), None, "nothing came back");
        assert_eq!(round_trip(&silent, &sent), None, "nothing was said");
        assert_eq!(round_trip(&sent, &other), None, "not an echo of it");
        assert_eq!(round_trip(&Envelope::default(), &sent), None);
    }

    #[test]
    fn a_late_stream_is_placed_on_the_wall_clock() {
        // The returned stream starts 0.3 s after the sent one and stalls
        // for 0.5 s once: the estimate still finds 250 ms.
        let said = speech(6.0, RATE, 3);
        let d = RATE as usize / 4;
        let (mut sent, mut ret) = (Envelope::default(), Envelope::default());
        for (k, a) in said.chunks(960).enumerate() {
            let t = 1.0 + (k + 1) as f64 * 0.02;
            sent.push(a, RATE, t);
        }
        // What comes back, from 0.3 s on (t = 1.3 s), with a stall at 3 s.
        let start = (0.3 * RATE as f64) as usize;
        let mut i = start;
        while i + 960 <= said.len() {
            let t = 1.0 + (i + 960) as f64 / RATE as f64;
            let stalled = (3.0..3.5).contains(&(t - 1.0));
            if !stalled {
                let b: Vec<f32> = (i..i + 960)
                    .map(|j| if j >= d { said[j - d] } else { 0.0 })
                    .collect();
                ret.push(&b, RATE, t);
            }
            i += 960;
        }
        let r = round_trip(&sent, &ret).expect("measured");
        assert!((r.delay_s - 0.25).abs() <= 0.015, "{}", r.delay_s);
    }

    #[test]
    fn estimate_delay_on_plain_bins() {
        // Not periodic (a periodic signal matches at more than one lag).
        let mut x = 12_345u32;
        let a: Vec<f32> = (0..300)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x % 100) as f32
            })
            .collect();
        let mut b = vec![0.0; 40];
        b.extend_from_slice(&a);
        assert_eq!(estimate_delay(&a, &b, 100).map(|x| x.0), Some(40));
        assert_eq!(estimate_delay(&a, &b, 30), None, "beyond the longest lag");
        assert_eq!(estimate_delay(&a[..20], &b, 100), None, "too short");
    }

    #[test]
    fn record_then_play_back_the_same_samples() {
        let mut t = EchoTest::new(-45.0);
        t.start(0.0);
        assert_eq!(t.mode(), Mode::Live);
        let said = speech(6.0, RATE, 11);
        t.record(1.0);
        let mut now = 1.0;
        for chunk in said.chunks(800) {
            now += chunk.len() as f64 / f64::from(RATE);
            t.push_input(chunk, RATE, now);
            t.tick(now);
            if !matches!(t.mode(), Mode::Recording { .. }) {
                break;
            }
            assert!(t.progress(now) <= 1.0);
        }
        assert!(matches!(t.mode(), Mode::Playing { .. }), "{:?}", t.mode());
        let clip = t.take_play().expect("once");
        assert_eq!(t.take_play(), None);
        assert_eq!(clip.rate, RATE);
        assert_eq!(clip.samples.len(), 5 * RATE as usize);
        assert_eq!(clip.samples[..], said[..clip.samples.len()]);
        assert!(t.playing());
        // The output meter follows the playback by the clock.
        let start = now;
        while t.playing() {
            now += 0.02;
            t.tick(now);
            assert!(now - start < 5.1, "ends after 5 s");
        }
        assert!(t.output.time() > 4.9, "{}", t.output.time());
        assert!(t.output.hold_db() > -10.0);
        assert!(t.output_wave.columns().iter().any(|&(_, hi)| hi > 0.2));
        assert_eq!(t.mode(), Mode::Live);
    }

    #[test]
    fn stop_ends_a_recording_or_playback() {
        let mut t = EchoTest::default();
        t.start(0.0);
        t.record(0.0);
        t.push_input(&speech(1.0, RATE, 1), RATE, 1.0);
        t.stop();
        t.tick(2.0);
        assert_eq!(t.mode(), Mode::Live);
        assert_eq!(t.take_play(), None);
        assert!(!t.playing());
    }

    #[test]
    fn the_speaking_lamp_follows_the_threshold() {
        let mut t = EchoTest::new(-30.0);
        t.start(0.0);
        // −40 dBFS: under the threshold.
        t.push_input(&sine(0.01 * 2f32.sqrt(), 200.0, 0.5, RATE), RATE, 0.5);
        assert!(!t.speaking());
        t.set_gate_db(-45.0);
        t.push_input(&sine(0.01 * 2f32.sqrt(), 200.0, 0.1, RATE), RATE, 0.6);
        assert!(t.speaking(), "a lower threshold opens it");
    }

    #[test]
    fn warnings_for_no_input_clipping_and_too_quiet() {
        let mut t = EchoTest::default();
        t.start(0.0);
        assert_eq!(t.warning(1.0), None, "not yet");
        assert_eq!(t.warning(3.5), Some(Warning::NoInput), "no samples at all");
        // Digital silence.
        let mut now = 0.0;
        let feed = |t: &mut EchoTest, s: &[f32], now: &mut f64| {
            for c in s.chunks(800) {
                *now += c.len() as f64 / f64::from(RATE);
                t.push_input(c, RATE, *now);
            }
        };
        let mut t = EchoTest::default();
        t.start(0.0);
        feed(&mut t, &vec![0.0; RATE as usize * 4], &mut now);
        assert_eq!(t.warning(now), Some(Warning::NoInput));
        // Speech in the green range: no warning.
        feed(&mut t, &speech(6.0, RATE, 5), &mut now);
        assert_eq!(t.warning(now), None);
        // A clipped sample.
        let mut loud = sine(0.5, 200.0, 0.2, RATE);
        loud[50] = 1.0;
        feed(&mut t, &loud, &mut now);
        assert_eq!(t.warning(now), Some(Warning::Clipping));
        // Speech at −40 dBFS for 6 s: too quiet (once the clip lamp is off).
        let quiet: Vec<f32> = speech(6.0, RATE, 9).iter().map(|s| s * 0.02).collect();
        feed(&mut t, &quiet, &mut now);
        assert_eq!(t.warning(now), Some(Warning::TooQuiet));
        // The input stops arriving: no input.
        assert_eq!(t.warning(now + 3.5), Some(Warning::NoInput));
        for w in [Warning::NoInput, Warning::Clipping, Warning::TooQuiet] {
            assert!(!w.text().is_empty());
        }
    }

    #[test]
    fn the_server_test_measures_the_returned_echo() {
        let mut t = EchoTest::default();
        t.start(0.0);
        t.server(true, 0.0);
        let said = speech(6.0, RATE, 21);
        let d = (0.35 * RATE as f32) as usize;
        let mut now = 0.0;
        for (k, a) in said.chunks(960).enumerate() {
            now = (k + 1) as f64 * 0.02;
            let back: Vec<f32> = (k * 960..k * 960 + a.len())
                .map(|i| if i >= d { said[i - d] * 0.5 } else { 0.0 })
                .collect();
            t.push_input(a, RATE, now);
            t.push_returned(&back, RATE, now);
            t.tick(now);
        }
        let r = t.round_trip().expect("measured");
        assert!((r.delay_s - 0.35).abs() <= 0.015, "{}", r.delay_s);
        assert!(t.output.hold_db() > -20.0, "the returned level");
        // Off: the returned audio no longer counts.
        t.server(false, now);
        assert_eq!(t.round_trip(), None);
        t.push_returned(&said[..960], RATE, now + 0.02);
        assert_eq!(t.output.time(), 0.0);
    }
}
