//! The LiveKit voice backend (spec §7; cargo feature `livekit`).
//!
//! - **Signalling and media:** the LiveKit Rust SDK (on LiveKit's prebuilt
//!   libwebrtc) on its own thread with a small Tokio runtime. Remote voices
//!   are subscribed explicitly (auto-subscribe off: nearest-N, §7).
//! - **Audio devices:** cpal on a separate audio thread (cpal streams must
//!   stay on the thread that made them on some platforms). The microphone
//!   and the speaker are opened only while in a call.
//! - **Processing:** the received voices are mixed by [`Mixer`] (per-voice
//!   gain and pan: spatial audio) instead of the SDK's platform playout,
//!   which has no per-participant volume. Echo cancellation, noise
//!   suppression and gain control come from WebRTC's audio processing
//!   module, fed with the microphone and, as the echo reference, the mix
//!   that is played.
//! - **Mute:** the microphone track stays published and is muted (others
//!   see it muted; unmuting is instant); while muted no samples are sent.
//! - **Who may hear the rider** ([`BackendCommand::SetSubscribers`],
//!   spec §7.1.7 Q9): LiveKit's track subscription permissions on the own
//!   microphone – the voice server refuses everyone not allowed, whatever
//!   their client does; kept across reconnects and new calls.
//! - **Echo test** (spec §7 *Echo bot*): with [`BackendCommand::SetEcho`]
//!   active, the processed microphone frames also go through an
//!   [`EchoLoop`] into the mixer as the voice [`ECHO_IDENTITY`] – in a call
//!   or, without one, with the devices opened just for it (the local
//!   loopback of solo rides).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use futures::StreamExt;
use livekit::options::TrackPublishOptions;
use livekit::participant::ParticipantTrackPermission;
use livekit::prelude::*;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use livekit::webrtc::native::apm::AudioProcessingModule;
use livekit::webrtc::prelude::{AudioFrame, AudioSourceOptions, RtcAudioSource};
use tokio::sync::mpsc as tmpsc;

use crate::backend::{BackendCommand, BackendEvent, Levels, VoiceBackend};
use crate::echo::{ECHO_IDENTITY, EchoLoop, EchoParams};
use crate::mix::{FRAME_SAMPLES, Mixer, Resampler, VOICE_RATE, to_channels, to_i16, to_mono};

/// How long a join may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Device lists are read at most this often (the menu asks every frame).
const DEVICE_CACHE: Duration = Duration::from_secs(2);

/// State shared by the network thread and the audio callbacks.
struct Shared {
    mixer: Mutex<Mixer>,
    apm: Mutex<AudioProcessingModule>,
    /// Microphone samples are sent (in a call, not muted).
    mic_live: AtomicBool,
    /// The microphone switch (the echo test echoes silence while muted).
    mic_muted: AtomicBool,
    /// The echo test's loopback.
    echo: Mutex<EchoLoop>,
    /// The microphone path of the current call (48 kHz mono blocks).
    capture: Mutex<Option<tmpsc::Sender<Vec<f32>>>>,
    /// The echo test page's tap (spec 7.1.14): the participant whose
    /// received voice is copied, and the copy (48 kHz mono).
    tap: Mutex<(Option<String>, Vec<f32>)>,
    /// No audio devices: samples come from [`LiveKitBackend::push_microphone`]
    /// and go to [`LiveKitBackend::pull_output`] (tests, servers without
    /// sound cards).
    headless: bool,
}

pub struct LiveKitBackend {
    commands: tmpsc::UnboundedSender<BackendCommand>,
    events: mpsc::Receiver<BackendEvent>,
    inputs: (Option<Instant>, Vec<String>),
    outputs: (Option<Instant>, Vec<String>),
    shared: Arc<Shared>,
    /// The network thread; joined on drop (see `Drop`).
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Default for LiveKitBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveKitBackend {
    /// The backend with the audio devices (cpal).
    pub fn new() -> Self {
        Self::build(false)
    }

    /// Without audio devices: feed the microphone with
    /// [`Self::push_microphone`], read the mix with [`Self::pull_output`].
    pub fn headless() -> Self {
        Self::build(true)
    }

    /// Headless: microphone samples (48 kHz mono, −1 … 1), sent while in a
    /// call and not muted. Returns whether a call takes them.
    pub fn push_microphone(&self, samples: &[f32]) -> bool {
        let tx = self.shared.capture.lock().ok().and_then(|c| c.clone());
        tx.is_some_and(|tx| tx.try_send(samples.to_vec()).is_ok())
    }

    /// Headless: the next `frames` of the voice mix (48 kHz, interleaved
    /// stereo).
    pub fn pull_output(&self, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * 2];
        if let Ok(mut m) = self.shared.mixer.lock() {
            m.pull_stereo(&mut out, None);
        }
        out
    }

    fn build(headless: bool) -> Self {
        let (commands, rx) = tmpsc::unbounded_channel();
        let (ev_tx, events) = mpsc::channel();
        let shared = Arc::new(Shared {
            mixer: Mutex::new(Mixer::default()),
            // Echo canceller, gain control, high-pass filter, noise suppression.
            apm: Mutex::new(AudioProcessingModule::new(true, true, true, true)),
            mic_live: AtomicBool::new(false),
            mic_muted: AtomicBool::new(false),
            echo: Mutex::new(EchoLoop::new()),
            capture: Mutex::new(None),
            tap: Mutex::new((None, Vec::new())),
            headless,
        });
        let worker_shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("ocw-voice".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_name("ocw-voice-rt")
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ =
                            ev_tx.send(BackendEvent::ConnectFailed(format!("voice runtime: {e}")));
                        return;
                    }
                };
                rt.block_on(Worker::new(worker_shared, ev_tx).run(rx));
            });
        let worker = spawned
            .inspect_err(|e| tracing::error!(%e, "voice thread did not start"))
            .ok();
        Self {
            commands,
            events,
            inputs: (None, Vec::new()),
            outputs: (None, Vec::new()),
            shared,
            worker,
        }
    }
}

/// Leaves the call and waits until the network and audio threads have
/// ended, so libwebrtc's objects (audio processing, the runtime's tasks) are
/// gone when the backend is. Without this they were torn down on those
/// threads while a new backend was being built: an access violation on
/// Windows (desktop tests that build one app after another).
impl Drop for LiveKitBackend {
    fn drop(&mut self) {
        // Closing the command channel ends the worker's loop.
        let (closed, _) = tmpsc::unbounded_channel();
        drop(std::mem::replace(&mut self.commands, closed));
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::warn!("voice thread panicked");
        }
    }
}

fn device_names(input: bool) -> Vec<String> {
    let host = cpal::default_host();
    let devices = if input {
        host.input_devices()
    } else {
        host.output_devices()
    };
    match devices {
        Ok(d) => d
            .filter_map(|d| d.description().ok().map(|d| d.name().to_owned()))
            .collect(),
        Err(e) => {
            tracing::warn!(%e, "audio devices");
            Vec::new()
        }
    }
}

fn cached(cache: &mut (Option<Instant>, Vec<String>), input: bool) -> Vec<String> {
    if cache.0.is_none_or(|t| t.elapsed() > DEVICE_CACHE) {
        *cache = (Some(Instant::now()), device_names(input));
    }
    cache.1.clone()
}

impl VoiceBackend for LiveKitBackend {
    fn available(&self) -> Result<(), String> {
        Ok(())
    }

    fn input_devices(&mut self) -> Vec<String> {
        cached(&mut self.inputs, true)
    }

    fn output_devices(&mut self) -> Vec<String> {
        cached(&mut self.outputs, false)
    }

    fn send(&mut self, cmd: BackendCommand) {
        if self.commands.send(cmd).is_err() {
            tracing::warn!("voice thread gone");
        }
    }

    fn poll(&mut self) -> Vec<BackendEvent> {
        self.events.try_iter().collect()
    }

    fn set_tap(&mut self, identity: Option<String>) {
        if let Ok(mut tap) = self.shared.tap.lock()
            && tap.0 != identity
        {
            *tap = (identity, Vec::new());
        }
    }

    fn push_test_microphone(&mut self, samples: &[f32]) {
        self.push_microphone(samples);
    }

    fn take_tap(&mut self) -> (Vec<f32>, u32) {
        let samples = self
            .shared
            .tap
            .lock()
            .map(|mut t| std::mem::take(&mut t.1))
            .unwrap_or_default();
        (samples, VOICE_RATE)
    }

    fn levels(&self) -> Levels {
        Levels {
            input: self.shared.echo.lock().map_or(0.0, |e| e.input_level()),
            echo: self
                .shared
                .mixer
                .lock()
                .map_or(0.0, |m| m.level(ECHO_IDENTITY)),
        }
    }
}

// ------------------------------------------------------------------ audio

enum AudioCmd {
    Start {
        input: Option<String>,
        output: Option<String>,
        capture: tmpsc::Sender<Vec<f32>>,
    },
    Stop,
}

/// The audio thread: owns the cpal streams.
/// Sets who may subscribe to the own microphone (`None`: everybody):
/// LiveKit's track subscription permissions, an allow list.
async fn permit(room: &Room, subscribers: &Option<Vec<String>>) {
    let (all, permissions) = match subscribers {
        None => (true, Vec::new()),
        Some(ids) => (
            false,
            ids.iter()
                .map(|id| ParticipantTrackPermission {
                    participant_identity: id.clone().into(),
                    allow_all: true,
                    allowed_track_sids: Vec::new(),
                })
                .collect(),
        ),
    };
    if let Err(e) = room
        .local_participant()
        .set_track_subscription_permissions(all, permissions)
        .await
    {
        tracing::warn!(%e, "voice: subscription permissions");
    }
}

fn audio_thread(
    shared: Arc<Shared>,
    rx: mpsc::Receiver<AudioCmd>,
    events: mpsc::Sender<BackendEvent>,
) {
    let mut streams: Vec<cpal::Stream> = Vec::new();
    for cmd in rx {
        streams.clear();
        if let AudioCmd::Start {
            input,
            output,
            capture,
        } = cmd
        {
            // Test runs never open a real microphone or speaker (spec
            // 11.4): voice still connects, sends test samples and taps.
            if ocw_core::audio_env::devices_off() {
                tracing::info!("voice: audio devices off (OCW_AUDIO=off)");
                drop(capture);
                continue;
            }
            let host = cpal::default_host();
            match open_output(&host, output.as_deref(), shared.clone()) {
                Ok(s) => streams.push(s),
                Err(e) => {
                    let _ = events.send(BackendEvent::DeviceError(format!("speaker: {e}")));
                }
            }
            match open_input(&host, input.as_deref(), capture) {
                Ok(s) => streams.push(s),
                Err(e) => {
                    let _ = events.send(BackendEvent::DeviceError(format!("microphone: {e}")));
                }
            }
        }
    }
}

fn find_device(host: &cpal::Host, name: Option<&str>, input: bool) -> Result<cpal::Device, String> {
    let default = || {
        if input {
            host.default_input_device()
        } else {
            host.default_output_device()
        }
        .ok_or_else(|| "no default device".to_owned())
    };
    let Some(name) = name else { return default() };
    let devices = if input {
        host.input_devices()
    } else {
        host.output_devices()
    }
    .map_err(|e| e.to_string())?;
    let found = devices
        .into_iter()
        .find(|d| d.description().is_ok_and(|desc| desc.name() == name));
    match found {
        Some(d) => Ok(d),
        None => default(),
    }
}

/// A 48 kHz config if the device has one, else its default.
fn pick_config(
    supported: Vec<cpal::SupportedStreamConfigRange>,
    default: Result<cpal::SupportedStreamConfig, cpal::DefaultStreamConfigError>,
) -> Result<cpal::StreamConfig, String> {
    let f32_48k = supported.iter().find(|r| {
        r.sample_format() == cpal::SampleFormat::F32
            && r.min_sample_rate() <= VOICE_RATE
            && r.max_sample_rate() >= VOICE_RATE
    });
    if let Some(r) = f32_48k {
        return Ok(r.with_sample_rate(VOICE_RATE).config());
    }
    let d = default.map_err(|e| e.to_string())?;
    if d.sample_format() != cpal::SampleFormat::F32 {
        return Err(format!("unsupported sample format {:?}", d.sample_format()));
    }
    Ok(d.config())
}

fn open_output(
    host: &cpal::Host,
    name: Option<&str>,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, String> {
    let device = find_device(host, name, false)?;
    let supported = device
        .supported_output_configs()
        .map(|c| c.collect())
        .unwrap_or_default();
    let config = pick_config(supported, device.default_output_config())?;
    let channels = usize::from(config.channels);
    let rate = config.sample_rate;
    let mut left = Resampler::new(VOICE_RATE, rate);
    let mut right = Resampler::new(VOICE_RATE, rate);
    // Stereo at the device rate, waiting to be played.
    let mut fifo: VecDeque<f32> = VecDeque::new();
    let mut block = vec![0.0f32; FRAME_SAMPLES * 2];
    let mut reference = Vec::new();
    // 10 ms chunks of the echo reference (i16, 48 kHz mono).
    let mut reverse: Vec<i16> = Vec::new();
    let (mut l_out, mut r_out) = (Vec::new(), Vec::new());
    let stream = device
        .build_output_stream(
            &config,
            move |out: &mut [f32], _| {
                let frames = out.len() / channels.max(1);
                while fifo.len() < frames * 2 {
                    if let Ok(mut m) = shared.mixer.lock() {
                        m.pull_stereo(&mut block, Some(&mut reference));
                    }
                    reverse.extend(reference.iter().map(|&s| to_i16(s)));
                    if reverse.len() >= FRAME_SAMPLES {
                        let n = reverse.len() / FRAME_SAMPLES * FRAME_SAMPLES;
                        if let Ok(mut apm) = shared.apm.lock() {
                            let _ =
                                apm.process_reverse_stream(&mut reverse[..n], VOICE_RATE as i32, 1);
                        }
                        reverse.drain(..n);
                    }
                    let l: Vec<f32> = block.iter().step_by(2).copied().collect();
                    let r: Vec<f32> = block.iter().skip(1).step_by(2).copied().collect();
                    l_out.clear();
                    r_out.clear();
                    left.process(&l, &mut l_out);
                    right.process(&r, &mut r_out);
                    for (a, b) in l_out.iter().zip(&r_out) {
                        fifo.push_back(*a);
                        fifo.push_back(*b);
                    }
                }
                let stereo: Vec<f32> = fifo.drain(..frames * 2).collect();
                to_channels(&stereo, channels, out);
            },
            |e| tracing::warn!(%e, "voice output"),
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

fn open_input(
    host: &cpal::Host,
    name: Option<&str>,
    capture: tmpsc::Sender<Vec<f32>>,
) -> Result<cpal::Stream, String> {
    let device = find_device(host, name, true)?;
    let supported = device
        .supported_input_configs()
        .map(|c| c.collect())
        .unwrap_or_default();
    let config = pick_config(supported, device.default_input_config())?;
    let channels = usize::from(config.channels);
    let mut resample = Resampler::new(config.sample_rate, VOICE_RATE);
    let stream = device
        .build_input_stream(
            &config,
            move |data: &[f32], _| {
                let mono = to_mono(data, channels);
                let mut out = Vec::with_capacity(mono.len() + 16);
                resample.process(&mono, &mut out);
                // Full: the sender is behind; dropping is better than delay.
                let _ = capture.try_send(out);
            },
            |e| tracing::warn!(%e, "voice input"),
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

// ---------------------------------------------------------------- network

struct Worker {
    shared: Arc<Shared>,
    events: mpsc::Sender<BackendEvent>,
    audio: mpsc::Sender<AudioCmd>,
    room: Option<Room>,
    track: Option<LocalAudioTrack>,
    source: Option<NativeAudioSource>,
    mic_muted: bool,
    input: Option<String>,
    output: Option<String>,
    /// Identities whose voice is wanted.
    wanted: BTreeSet<String>,
    /// Who may subscribe to the own microphone (`None`: everybody).
    subscribers: Option<Vec<String>>,
    /// Running receive tasks per identity.
    streams: BTreeMap<String, tokio::task::JoinHandle<()>>,
    capture_task: Option<tokio::task::JoinHandle<()>>,
    /// The echo test as last told, and its placement.
    echo: EchoParams,
    echo_place: Option<(f32, f32)>,
    /// Joined when the worker ends (after `audio` is dropped).
    audio_thread: Option<std::thread::JoinHandle<()>>,
}

impl Worker {
    fn new(shared: Arc<Shared>, events: mpsc::Sender<BackendEvent>) -> Self {
        let (audio, audio_rx) = mpsc::channel();
        let (s, e) = (shared.clone(), events.clone());
        let audio_thread = std::thread::Builder::new()
            .name("ocw-voice-audio".into())
            .spawn(move || audio_thread(s, audio_rx, e))
            .inspect_err(|err| tracing::error!(%err, "voice audio thread did not start"))
            .ok();
        Self {
            shared,
            events,
            audio,
            room: None,
            track: None,
            source: None,
            mic_muted: false,
            input: None,
            output: None,
            wanted: BTreeSet::new(),
            subscribers: None,
            streams: BTreeMap::new(),
            capture_task: None,
            echo: EchoParams::default(),
            echo_place: None,
            audio_thread,
        }
    }

    fn emit(&self, e: BackendEvent) {
        let _ = self.events.send(e);
    }

    async fn run(mut self, mut commands: tmpsc::UnboundedReceiver<BackendCommand>) {
        let mut room_events: Option<tmpsc::UnboundedReceiver<RoomEvent>> = None;
        loop {
            tokio::select! {
                cmd = commands.recv() => match cmd {
                    Some(cmd) => {
                        if let Some(rx) = self.command(cmd).await {
                            room_events = Some(rx);
                        }
                        if self.room.is_none() {
                            room_events = None;
                        }
                        self.sync_local();
                    }
                    None => break,
                },
                ev = async { room_events.as_mut()?.recv().await }, if room_events.is_some() => {
                    match ev {
                        Some(ev) => self.room_event(ev),
                        None => {
                            room_events = None;
                            if self.room.is_some() {
                                self.cleanup();
                                self.emit(BackendEvent::Disconnected { reason: "connection closed".into() });
                            }
                        }
                    }
                    self.sync_local();
                },
            }
        }
        self.leave().await;
        // Dropping the worker closes the audio channel; the audio thread
        // then closes its streams and ends.
        let audio = self.audio_thread.take();
        drop(self);
        if let Some(audio) = audio {
            let _ = audio.join();
        }
    }

    async fn command(
        &mut self,
        cmd: BackendCommand,
    ) -> Option<tmpsc::UnboundedReceiver<RoomEvent>> {
        match cmd {
            BackendCommand::Connect { url, token } => return self.connect(&url, &token).await,
            BackendCommand::Disconnect => {
                self.leave().await;
                self.emit(BackendEvent::Disconnected {
                    reason: String::new(),
                });
            }
            BackendCommand::SetMicMuted(m) => {
                self.mic_muted = m;
                self.shared.mic_muted.store(m, Ordering::SeqCst);
                if let Some(t) = &self.track {
                    if m { t.mute() } else { t.unmute() }
                }
                self.shared
                    .mic_live
                    .store(self.room.is_some() && !m, Ordering::SeqCst);
            }
            BackendCommand::SetSpeakerMuted(m) => {
                if let Ok(mut mx) = self.shared.mixer.lock() {
                    mx.muted = m;
                }
            }
            BackendCommand::SetInputDevice(d) => {
                self.input = d;
                self.restart_audio();
            }
            BackendCommand::SetOutputDevice(d) => {
                self.output = d;
                self.restart_audio();
            }
            BackendCommand::Subscribe { identity, on } => {
                if on {
                    self.wanted.insert(identity.clone());
                } else {
                    self.wanted.remove(&identity);
                    if let Some(h) = self.streams.remove(&identity) {
                        h.abort();
                    }
                    if let Ok(mut mx) = self.shared.mixer.lock() {
                        mx.remove(&identity);
                    }
                }
                if let Some(room) = &self.room {
                    for p in room.remote_participants().values() {
                        if p.identity().as_str() == identity {
                            for publication in p.track_publications().values() {
                                if publication.kind() == TrackKind::Audio {
                                    publication.set_subscribed(on);
                                }
                            }
                        }
                    }
                }
            }
            BackendCommand::SetPlacement {
                identity,
                gain,
                pan,
            } => {
                if identity == ECHO_IDENTITY {
                    self.echo_place = Some((gain, pan));
                }
                if let Ok(mut mx) = self.shared.mixer.lock() {
                    mx.set_placement(&identity, gain, pan);
                }
            }
            BackendCommand::SetSubscribers(allowed) => {
                self.subscribers = allowed;
                self.apply_subscribers().await;
            }
            BackendCommand::PlayCue(c) => {
                if let Ok(mut mx) = self.shared.mixer.lock() {
                    mx.play_cue(c);
                }
            }
            BackendCommand::SetEcho(p) => {
                if let Ok(mut e) = self.shared.echo.lock() {
                    e.set(p);
                }
                if !p.active
                    && let Ok(mut mx) = self.shared.mixer.lock()
                {
                    mx.flush(ECHO_IDENTITY);
                }
                self.echo = p;
            }
        }
        None
    }

    /// Tells the voice server who may subscribe to the own microphone.
    async fn apply_subscribers(&self) {
        if let Some(room) = &self.room {
            permit(room, &self.subscribers).await;
        }
    }

    /// The echo test's local loopback (spec §7): without a call, the
    /// devices are open while the echo test is active, and closed after.
    fn sync_local(&mut self) {
        if self.room.is_some() {
            return;
        }
        match (self.echo.active, self.capture_task.is_some()) {
            (true, false) => {
                self.start_capture(None);
                if let Some((gain, pan)) = self.echo_place
                    && let Ok(mut mx) = self.shared.mixer.lock()
                {
                    mx.set_placement(ECHO_IDENTITY, gain, pan);
                }
            }
            (false, true) => self.cleanup(),
            _ => {}
        }
    }

    async fn connect(
        &mut self,
        url: &str,
        token: &str,
    ) -> Option<tmpsc::UnboundedReceiver<RoomEvent>> {
        self.leave().await;
        let mut options = RoomOptions::default();
        options.auto_subscribe = false;
        let (room, rx) =
            match tokio::time::timeout(CONNECT_TIMEOUT, Room::connect(url, token, options)).await {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => {
                    self.emit(BackendEvent::ConnectFailed(e.to_string()));
                    return None;
                }
                Err(_) => {
                    self.emit(BackendEvent::ConnectFailed("timed out".into()));
                    return None;
                }
            };
        // Processing is ours (the APM above), not the source's.
        let source = NativeAudioSource::new(
            AudioSourceOptions {
                echo_cancellation: false,
                noise_suppression: false,
                auto_gain_control: false,
            },
            VOICE_RATE,
            1,
            0,
        );
        let track = LocalAudioTrack::create_audio_track(
            "microphone",
            RtcAudioSource::Native(source.clone()),
        );
        let options = TrackPublishOptions {
            source: TrackSource::Microphone,
            dtx: true,
            ..Default::default()
        };
        if let Err(e) = room
            .local_participant()
            .publish_track(LocalTrack::Audio(track.clone()), options)
            .await
        {
            let _ = room.close().await;
            self.emit(BackendEvent::ConnectFailed(format!(
                "publishing the microphone: {e}"
            )));
            return None;
        }
        if self.mic_muted {
            track.mute();
        }
        // Who may hear the rider, before anyone can subscribe for long.
        if self.subscribers.is_some() {
            permit(&room, &self.subscribers).await;
        }
        self.emit(BackendEvent::Connected { room: room.name() });
        for p in room.remote_participants().values() {
            self.emit(BackendEvent::ParticipantJoined {
                identity: p.identity().as_str().to_owned(),
                name: p.name(),
            });
        }
        self.room = Some(room);
        self.track = Some(track);
        self.source = Some(source.clone());
        self.shared
            .mic_live
            .store(!self.mic_muted, Ordering::SeqCst);
        self.start_capture(Some(source));
        if let Some((gain, pan)) = self.echo_place
            && let Ok(mut mx) = self.shared.mixer.lock()
        {
            mx.set_placement(ECHO_IDENTITY, gain, pan);
        }
        Some(rx)
    }

    /// The microphone path: 48 kHz mono blocks from the audio thread →
    /// 10 ms frames → audio processing → the published source (in a call)
    /// and the echo test's loopback (while it is active).
    fn start_capture(&mut self, source: Option<NativeAudioSource>) {
        if let Some(t) = self.capture_task.take() {
            t.abort();
        }
        let (tx, mut rx) = tmpsc::channel::<Vec<f32>>(64);
        let shared = self.shared.clone();
        self.capture_task = Some(tokio::spawn(async move {
            let mut pending: Vec<i16> = Vec::new();
            while let Some(block) = rx.recv().await {
                pending.extend(block.iter().map(|&s| to_i16(s)));
                while pending.len() >= FRAME_SAMPLES {
                    let mut frame: Vec<i16> = pending.drain(..FRAME_SAMPLES).collect();
                    let live = source.is_some() && shared.mic_live.load(Ordering::SeqCst);
                    let echo = shared.echo.lock().is_ok_and(|e| e.active());
                    if !live && !echo {
                        continue;
                    }
                    if let Ok(mut apm) = shared.apm.lock() {
                        let _ = apm.process_stream(&mut frame, VOICE_RATE as i32, 1);
                    }
                    if echo {
                        let unmuted = !shared.mic_muted.load(Ordering::SeqCst);
                        let out = shared
                            .echo
                            .lock()
                            .ok()
                            .and_then(|mut e| e.capture(&frame, unmuted));
                        if let Some(out) = out
                            && let Ok(mut mx) = shared.mixer.lock()
                        {
                            mx.push(ECHO_IDENTITY, &out);
                        }
                    }
                    let Some(source) = source.as_ref().filter(|_| live) else {
                        continue;
                    };
                    let f = AudioFrame {
                        data: Cow::Owned(frame),
                        sample_rate: VOICE_RATE,
                        num_channels: 1,
                        samples_per_channel: FRAME_SAMPLES as u32,
                    };
                    if let Err(e) = source.capture_frame(&f).await {
                        tracing::debug!(%e, "voice frame");
                    }
                }
            }
        }));
        if let Ok(mut c) = self.shared.capture.lock() {
            *c = Some(tx.clone());
        }
        if self.shared.headless {
            return;
        }
        let _ = self.audio.send(AudioCmd::Start {
            input: self.input.clone(),
            output: self.output.clone(),
            capture: tx,
        });
    }

    fn restart_audio(&mut self) {
        if self.capture_task.is_some() {
            self.start_capture(self.source.clone());
        }
    }

    fn room_event(&mut self, ev: RoomEvent) {
        match ev {
            RoomEvent::ParticipantConnected(p) => self.emit(BackendEvent::ParticipantJoined {
                identity: p.identity().as_str().to_owned(),
                name: p.name(),
            }),
            RoomEvent::ParticipantDisconnected(p) => {
                let identity = p.identity().as_str().to_owned();
                if let Some(h) = self.streams.remove(&identity) {
                    h.abort();
                }
                if let Ok(mut mx) = self.shared.mixer.lock() {
                    mx.remove(&identity);
                }
                self.emit(BackendEvent::ParticipantLeft { identity });
            }
            RoomEvent::TrackPublished {
                publication,
                participant,
            } => {
                if publication.kind() == TrackKind::Audio
                    && self.wanted.contains(participant.identity().as_str())
                {
                    publication.set_subscribed(true);
                }
            }
            RoomEvent::TrackSubscribed {
                track: RemoteTrack::Audio(audio),
                participant,
                ..
            } => {
                let identity = participant.identity().as_str().to_owned();
                let shared = self.shared.clone();
                let id = identity.clone();
                let handle = tokio::spawn(async move {
                    let mut stream =
                        NativeAudioStream::new(audio.rtc_track(), VOICE_RATE as i32, 1);
                    while let Some(frame) = stream.next().await {
                        if let Ok(mut mx) = shared.mixer.lock() {
                            mx.push(&id, &frame.data);
                        }
                        if let Ok(mut tap) = shared.tap.lock()
                            && tap.0.as_deref() == Some(id.as_str())
                        {
                            tap.1
                                .extend(frame.data.iter().map(|&s| f32::from(s) / 32768.0));
                            let over = tap.1.len().saturating_sub(crate::backend::MAX_TAP_SAMPLES);
                            tap.1.drain(..over);
                        }
                    }
                });
                if let Some(old) = self.streams.insert(identity, handle) {
                    old.abort();
                }
            }
            RoomEvent::TrackUnsubscribed { participant, .. } => {
                let identity = participant.identity().as_str().to_owned();
                if let Some(h) = self.streams.remove(&identity) {
                    h.abort();
                }
            }
            RoomEvent::TrackMuted { participant, .. } => {
                self.emit(BackendEvent::ParticipantMuted {
                    identity: participant.identity().as_str().to_owned(),
                    muted: true,
                })
            }
            RoomEvent::TrackUnmuted { participant, .. } => {
                self.emit(BackendEvent::ParticipantMuted {
                    identity: participant.identity().as_str().to_owned(),
                    muted: false,
                })
            }
            RoomEvent::ActiveSpeakersChanged { speakers } => self.emit(BackendEvent::Speaking(
                speakers
                    .iter()
                    .map(|p| p.identity().as_str().to_owned())
                    .collect(),
            )),
            RoomEvent::Reconnecting => self.emit(BackendEvent::Reconnecting),
            RoomEvent::Reconnected => self.emit(BackendEvent::Reconnected),
            RoomEvent::Disconnected { reason } => {
                self.cleanup();
                self.emit(BackendEvent::Disconnected {
                    reason: format!("{reason:?}"),
                });
            }
            _ => {}
        }
    }

    /// Drops the call's state (the room is gone or going).
    fn cleanup(&mut self) {
        self.room = None;
        self.track = None;
        self.source = None;
        self.shared.mic_live.store(false, Ordering::SeqCst);
        for (_, h) in std::mem::take(&mut self.streams) {
            h.abort();
        }
        if let Some(t) = self.capture_task.take() {
            t.abort();
        }
        self.wanted.clear();
        if let Ok(mut c) = self.shared.capture.lock() {
            *c = None;
        }
        if let Ok(mut mx) = self.shared.mixer.lock() {
            mx.clear();
        }
        let _ = self.audio.send(AudioCmd::Stop);
    }

    async fn leave(&mut self) {
        if let Some(room) = self.room.take() {
            let _ = room.close().await;
        }
        self.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The echo test without a call (spec §7 *Echo bot*): the headless
    /// backend runs the local loopback - microphone in, through the audio
    /// processing module, delayed into the mix.
    #[test]
    fn local_echo_without_a_call() {
        let mut b = LiveKitBackend::headless();
        b.send(BackendCommand::SetEcho(EchoParams {
            active: true,
            delay_ms: 100,
            record_gain: 1.0,
        }));
        b.send(BackendCommand::SetPlacement {
            identity: ECHO_IDENTITY.into(),
            gain: 1.0,
            pan: 0.0,
        });
        let start = Instant::now();
        let tone: Vec<f32> = (0..FRAME_SAMPLES)
            .map(|i| 0.4 * (std::f32::consts::TAU * 300.0 * i as f32 / VOICE_RATE as f32).sin())
            .collect();
        // Wait for the loopback's capture path.
        while !b.push_microphone(&tone) {
            assert!(start.elapsed() < Duration::from_secs(5), "no loopback");
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut heard = 0.0f32;
        for _ in 0..200 {
            b.push_microphone(&tone);
            std::thread::sleep(Duration::from_millis(5));
            let out = b.pull_output(FRAME_SAMPLES);
            heard = heard.max(out.iter().fold(0.0, |m, s| m.max(s.abs())));
        }
        assert!(heard > 0.01, "the echo is heard: {heard}");
        assert!(b.levels().input > 0.0);
        // Off: the loopback closes.
        b.send(BackendCommand::SetEcho(EchoParams::default()));
        let start = Instant::now();
        while b.push_microphone(&tone) {
            assert!(start.elapsed() < Duration::from_secs(5), "still open");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Regression (Windows access violation): dropping the backend waits
    /// for its threads, so everything it shared with them is gone at once.
    #[test]
    fn drop_ends_the_threads() {
        for _ in 0..3 {
            let mut b = LiveKitBackend::headless();
            b.send(BackendCommand::SetMicMuted(true));
            let shared = Arc::downgrade(&b.shared);
            drop(b);
            assert!(shared.upgrade().is_none(), "threads still hold the state");
        }
    }
}
