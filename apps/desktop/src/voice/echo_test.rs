//! The echo test page's microphone and playback on the desktop (spec
//! 7.1.14; the page itself is shared: `ocw_ui::echo_test`): cpal, on its
//! own thread (a `cpal::Stream` is not `Send` everywhere), with the voice
//! devices (`voice.input`, `voice.output`; a missing one falls back to
//! the default). The microphone is read raw – no echo cancellation, gain
//! control or noise suppression – so the meter shows what the microphone
//! really picks up; it is open only while the page is, and works without
//! the `voice` feature (no LiveKit needed for the local test).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use bevy::prelude::*;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ocw_ui::echo_test::{EchoCapture, EchoTestHost};
use ocw_voice::mix::{Resampler, to_mono};

/// The most microphone samples kept between two frames (2 s at 48 kHz).
const MAX_QUEUED: usize = 96_000;

#[derive(Default)]
struct Shared {
    mic: Mutex<VecDeque<f32>>,
    rate: AtomicU32,
    input: Mutex<String>,
    output: Mutex<String>,
    error: Mutex<Option<String>>,
    /// The clip being played (at the output's rate), where, the volume.
    play: Mutex<Option<(Vec<f32>, usize, f32)>>,
    out_rate: AtomicU32,
}

enum Cmd {
    Start(Option<String>, Option<String>),
    Stop,
}

/// The audio thread's handle (a resource while the app runs).
#[derive(Resource)]
struct EchoAudio {
    tx: Mutex<mpsc::Sender<Cmd>>,
    shared: Arc<Shared>,
}

fn audio(world: &mut World) -> &EchoAudio {
    if !world.contains_resource::<EchoAudio>() {
        let shared = Arc::new(Shared::default());
        let (tx, rx) = mpsc::channel();
        let s = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("ocw-echo-test".into())
            .spawn(move || run(s, rx));
        if let Err(e) = spawned
            && let Ok(mut err) = shared.error.lock()
        {
            *err = Some(format!("no audio thread: {e}"));
        }
        world.insert_resource(EchoAudio {
            tx: Mutex::new(tx),
            shared,
        });
    }
    world.resource::<EchoAudio>()
}

fn send(world: &mut World, cmd: Cmd) {
    if let Ok(tx) = audio(world).tx.lock() {
        let _ = tx.send(cmd);
    }
}

/// The page's host (inserted by the voice plugin).
pub fn host() -> EchoTestHost {
    EchoTestHost {
        start: |world, input, output| {
            let a = audio(world);
            if let Ok(mut q) = a.shared.mic.lock() {
                q.clear();
            }
            if let Ok(mut e) = a.shared.error.lock() {
                *e = None;
            }
            send(world, Cmd::Start(input, output));
        },
        stop: |world| {
            if let Some(a) = world.get_resource::<EchoAudio>()
                && let Ok(mut p) = a.shared.play.lock()
            {
                *p = None;
            }
            if world.contains_resource::<EchoAudio>() {
                send(world, Cmd::Stop);
            }
        },
        take: |world| {
            let a = audio(world);
            let s = &a.shared;
            EchoCapture {
                samples: s
                    .mic
                    .lock()
                    .map(|mut q| q.drain(..).collect())
                    .unwrap_or_default(),
                rate: s.rate.load(Ordering::Relaxed),
                input: s.input.lock().map(|n| n.clone()).unwrap_or_default(),
                output: s.output.lock().map(|n| n.clone()).unwrap_or_default(),
                error: s.error.lock().ok().and_then(|e| e.clone()),
                hint: None,
            }
        },
        play: |world, clip, volume| {
            let a = audio(world);
            let rate = a.shared.out_rate.load(Ordering::Relaxed);
            if rate == 0 {
                return;
            }
            let mut out = Vec::with_capacity(
                clip.samples.len() * rate as usize / clip.rate.max(1) as usize + 16,
            );
            Resampler::new(clip.rate, rate).process(&clip.samples, &mut out);
            if let Ok(mut p) = a.shared.play.lock() {
                *p = Some((out, 0, volume));
            }
        },
        stop_play: |world| {
            if let Some(a) = world.get_resource::<EchoAudio>()
                && let Ok(mut p) = a.shared.play.lock()
            {
                *p = None;
            }
        },
    }
}

/// A device's name as the user sees and saves it (as the game audio).
fn name_of(d: &cpal::Device) -> String {
    d.description()
        .map(|d| d.name().trim().to_owned())
        .unwrap_or_default()
}

fn find(host: &cpal::Host, name: Option<&str>, input: bool) -> Result<cpal::Device, String> {
    let default = || {
        if input {
            host.default_input_device()
        } else {
            host.default_output_device()
        }
        .ok_or_else(|| {
            if input {
                "no microphone found".to_owned()
            } else {
                "no speaker found".to_owned()
            }
        })
    };
    let Some(name) = name else {
        return default();
    };
    let list = if input {
        host.input_devices()
    } else {
        host.output_devices()
    };
    let found = list
        .map_err(|e| e.to_string())?
        .find(|d| name_of(d).eq_ignore_ascii_case(name.trim()));
    // A saved device that is gone: the default (spec 2.4).
    found.map_or_else(default, Ok)
}

fn run(shared: Arc<Shared>, rx: mpsc::Receiver<Cmd>) {
    let mut streams: Vec<cpal::Stream> = Vec::new();
    for cmd in rx {
        streams.clear();
        let Cmd::Start(input, output) = cmd else {
            shared.rate.store(0, Ordering::Relaxed);
            continue;
        };
        // Unit tests never open a real device: the menu walk opens every
        // page in several test apps at once, and their parallel WASAPI
        // streams crashed the Windows test run (0xC0000005).
        if cfg!(test) {
            if let Ok(mut err) = shared.error.lock() {
                *err = Some("no audio devices in unit tests".into());
            }
            continue;
        }
        // Test runs never open a real microphone or speaker (spec 11.4).
        if ocw_core::audio_env::devices_off() {
            if let Ok(mut err) = shared.error.lock() {
                *err = Some("audio devices off (OCW_AUDIO=off)".into());
            }
            continue;
        }
        let host = cpal::default_host();
        match open_input(&host, input.as_deref(), shared.clone()) {
            Ok(s) => streams.push(s),
            Err(e) => {
                tracing::warn!("echo test: microphone: {e}");
                if let Ok(mut err) = shared.error.lock() {
                    *err = Some(e);
                }
            }
        }
        match open_output(&host, output.as_deref(), shared.clone()) {
            Ok(s) => streams.push(s),
            Err(e) => tracing::warn!("echo test: speaker: {e}"),
        }
    }
}

fn open_input(
    host: &cpal::Host,
    name: Option<&str>,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, String> {
    let device = find(host, name, true)?;
    let config = device.default_input_config().map_err(|e| e.to_string())?;
    let channels = usize::from(config.channels());
    let rate = config.sample_rate();
    if let Ok(mut n) = shared.input.lock() {
        *n = name_of(&device);
    }
    shared.rate.store(rate, Ordering::Relaxed);
    let sc = config.config();
    let push = move |mono: Vec<f32>| {
        if let Ok(mut q) = shared.mic.lock() {
            q.extend(mono);
            let over = q.len().saturating_sub(MAX_QUEUED);
            q.drain(..over);
        }
    };
    let on_error = |e: cpal::StreamError| tracing::warn!("echo test: microphone: {e}");
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => device.build_input_stream(
            &sc,
            move |data: &[f32], _: &cpal::InputCallbackInfo| push(to_mono(data, channels)),
            on_error,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            &sc,
            move |data: &[i16], _: &cpal::InputCallbackInfo| {
                let f: Vec<f32> = data.iter().map(|&s| f32::from(s) / 32768.0).collect();
                push(to_mono(&f, channels))
            },
            on_error,
            None,
        ),
        other => return Err(format!("unsupported microphone format {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

fn open_output(
    host: &cpal::Host,
    name: Option<&str>,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, String> {
    let device = find(host, name, false)?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    if config.sample_format() != cpal::SampleFormat::F32 {
        return Err(format!(
            "unsupported speaker format {:?}",
            config.sample_format()
        ));
    }
    let channels = usize::from(config.channels()).max(1);
    shared
        .out_rate
        .store(config.sample_rate(), Ordering::Relaxed);
    if let Ok(mut n) = shared.output.lock() {
        *n = name_of(&device);
    }
    let stream = device
        .build_output_stream(
            &config.config(),
            move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
                out.fill(0.0);
                // Never block the device: skip a frame when the page holds it.
                let Ok(mut p) = shared.play.try_lock() else {
                    return;
                };
                let Some((clip, pos, volume)) = p.as_mut() else {
                    return;
                };
                for frame in out.chunks_mut(channels) {
                    let Some(&s) = clip.get(*pos) else { break };
                    *pos += 1;
                    frame.fill((s * *volume).clamp(-1.0, 1.0));
                }
                if *pos >= clip.len() {
                    *p = None;
                }
            },
            |e| tracing::warn!("echo test: speaker: {e}"),
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_voice::echo_test::Clip;

    /// The host before the page opens anything (tests never open a real
    /// device): nothing captured, nothing played, stopping is safe.
    #[test]
    fn the_host_is_quiet_until_started() {
        let mut world = World::new();
        let h = host();
        (h.stop)(&mut world);
        let got = (h.take)(&mut world);
        assert!(got.samples.is_empty() && got.rate == 0 && got.error.is_none());
        // No output open: a clip is not queued.
        (h.play)(
            &mut world,
            &Clip {
                samples: vec![0.0; 480],
                rate: 48_000,
            },
            1.0,
        );
        let a = world.resource::<EchoAudio>();
        assert!(a.shared.play.lock().unwrap().is_none());
        (h.stop_play)(&mut world);
        (h.stop)(&mut world);
    }
}
