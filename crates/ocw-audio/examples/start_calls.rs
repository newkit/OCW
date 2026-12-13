//! The last seconds of a start pen as the game's mixer plays them
//! (spec 6.2 *Start pen*), rendered offline to a WAV file – no device,
//! nothing reaches a speaker: the calls of the last `--from` seconds in
//! one announcer's voice ("10" … "1", "Gooo!"), as the apps' feed sends
//! them (each call once, when the count on the screen changes, 50 frames
//! a second), then the rider pedals off for a few seconds.
//!
//! `cargo run -p ocw-audio --example start_calls -- female|male OUT.wav [SECONDS]`
//! (48 kHz, 16-bit stereo; SECONDS before GO, default 15).

use std::io::Write;
use web_time::Instant;

use ocw_audio::cues::{Cue, start_call_cue};
use ocw_audio::mix::Mix;
use ocw_audio::mixer::{Mixer, MixerMsg};
use ocw_audio::ride::{RideInput, ride_params};
use ocw_sim::event::{Announcer, StartCall};

const RATE: u32 = 48_000;
const FPS: u32 = 50;
/// Seconds after GO.
const AFTER_S: f64 = 3.0;

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (voice, out) = match (args.first().map(String::as_str), args.get(1)) {
        (Some("female"), Some(o)) => (Announcer::Female, o.clone()),
        (Some("male"), Some(o)) => (Announcer::Male, o.clone()),
        _ => {
            eprintln!("usage: start_calls female|male OUT.wav [SECONDS]");
            std::process::exit(2);
        }
    };
    let from_s: f64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(15.0);
    let mut mixer = Mixer::new(RATE, Mix::default().gains());
    let step = (RATE / FPS) as usize;
    let mut buf = vec![0.0f32; step * 2];
    let mut pcm: Vec<i16> = Vec::new();
    let mut prev: Option<StartCall> = None;
    let frames = ((from_s + AFTER_S) * f64::from(FPS)).round() as u32;
    for i in 0..frames {
        let remaining = from_s - f64::from(i) / f64::from(FPS);
        let call = StartCall::at(remaining);
        if let Some(cue) = start_call_cue(prev, call, voice) {
            if let Cue::Announce(_, c) = cue {
                eprintln!("{:6.2} s before GO: {:?}", remaining.max(0.0), c);
            }
            mixer.apply(MixerMsg::Cue(cue, Instant::now()));
        }
        prev = call;
        // Held in the pen, then off at about 1 m/s² with 300 W.
        let after = (-remaining).max(0.0);
        mixer.apply(MixerMsg::Ride(ride_params(&RideInput {
            speed_mps: after.min(8.0),
            cadence_rpm: (after > 0.0).then_some(85.0),
            power_w: if after > 0.0 { 300.0 } else { 0.0 },
            surface: ocw_world::Surface::Asphalt,
        })));
        mixer.render(&mut buf, 2);
        pcm.extend(
            buf.iter()
                .map(|s| (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16),
        );
    }
    write_wav(&out, &pcm)?;
    eprintln!(
        "{out}: {:.1} s, {voice:?} voice",
        pcm.len() as f64 / 2.0 / f64::from(RATE)
    );
    Ok(())
}

fn write_wav(path: &str, pcm: &[i16]) -> std::io::Result<()> {
    let data = (pcm.len() * 2) as u32;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?; // PCM
    f.write_all(&2u16.to_le_bytes())?; // stereo
    f.write_all(&RATE.to_le_bytes())?;
    f.write_all(&(RATE * 4).to_le_bytes())?;
    f.write_all(&4u16.to_le_bytes())?;
    f.write_all(&16u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&data.to_le_bytes())?;
    for s in pcm {
        f.write_all(&s.to_le_bytes())?;
    }
    f.flush()
}
