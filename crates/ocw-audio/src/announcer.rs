//! The start's announcer (spec 6.2 *Start pen*): spoken clips of the
//! start's calls – "Three minutes to the start", "Two minutes to the
//! start", "One minute. Get ready, everybody!", "Ten" … "One", "Go!" – in
//! two voices, a female and a male one, drawn 50 / 50 per event by the
//! server ([`ocw_sim::event::Announcer`]).
//!
//! The only recorded sounds of the game: short clips made with an
//! open-licence text-to-speech (the female voice: piper's
//! en_US-ljspeech-high, trained on public-domain recordings; the male
//! voice: Kokoro-82M's am_fenrir, Apache-2.0), 16 kHz mono 16-bit WAV
//! compiled in; every
//! file with its licence in `data/manifest.toml` (spec 13; a test checks
//! it). `tools/announcer/` makes them again.

use std::sync::OnceLock;

use ocw_sim::event::{Announcer, StartCall};

/// The clips' sample rate (Hz).
pub const CLIP_RATE: u32 = 16_000;

/// The WAV bytes of `voice`'s clip `name` (`StartCall::clip`).
fn bytes(voice: Announcer, name: &str) -> Option<&'static [u8]> {
    Some(match (voice.name(), name) {
        ("female", "three-minutes") => include_bytes!("../data/announcer/female/three-minutes.wav"),
        ("female", "two-minutes") => include_bytes!("../data/announcer/female/two-minutes.wav"),
        ("female", "one-minute") => include_bytes!("../data/announcer/female/one-minute.wav"),
        ("female", "count-10") => include_bytes!("../data/announcer/female/count-10.wav"),
        ("female", "count-9") => include_bytes!("../data/announcer/female/count-9.wav"),
        ("female", "count-8") => include_bytes!("../data/announcer/female/count-8.wav"),
        ("female", "count-7") => include_bytes!("../data/announcer/female/count-7.wav"),
        ("female", "count-6") => include_bytes!("../data/announcer/female/count-6.wav"),
        ("female", "count-5") => include_bytes!("../data/announcer/female/count-5.wav"),
        ("female", "count-4") => include_bytes!("../data/announcer/female/count-4.wav"),
        ("female", "count-3") => include_bytes!("../data/announcer/female/count-3.wav"),
        ("female", "count-2") => include_bytes!("../data/announcer/female/count-2.wav"),
        ("female", "count-1") => include_bytes!("../data/announcer/female/count-1.wav"),
        ("female", "go") => include_bytes!("../data/announcer/female/go.wav"),
        ("male", "three-minutes") => include_bytes!("../data/announcer/male/three-minutes.wav"),
        ("male", "two-minutes") => include_bytes!("../data/announcer/male/two-minutes.wav"),
        ("male", "one-minute") => include_bytes!("../data/announcer/male/one-minute.wav"),
        ("male", "count-10") => include_bytes!("../data/announcer/male/count-10.wav"),
        ("male", "count-9") => include_bytes!("../data/announcer/male/count-9.wav"),
        ("male", "count-8") => include_bytes!("../data/announcer/male/count-8.wav"),
        ("male", "count-7") => include_bytes!("../data/announcer/male/count-7.wav"),
        ("male", "count-6") => include_bytes!("../data/announcer/male/count-6.wav"),
        ("male", "count-5") => include_bytes!("../data/announcer/male/count-5.wav"),
        ("male", "count-4") => include_bytes!("../data/announcer/male/count-4.wav"),
        ("male", "count-3") => include_bytes!("../data/announcer/male/count-3.wav"),
        ("male", "count-2") => include_bytes!("../data/announcer/male/count-2.wav"),
        ("male", "count-1") => include_bytes!("../data/announcer/male/count-1.wav"),
        ("male", "go") => include_bytes!("../data/announcer/male/go.wav"),
        _ => return None,
    })
}

/// A 16-bit mono PCM WAV's samples (`None`: not such a file).
pub fn parse_wav(b: &[u8]) -> Option<(u32, Vec<i16>)> {
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return None;
    }
    let (mut at, mut rate, mut fmt_ok) = (12, 0, false);
    while at + 8 <= b.len() {
        let id = &b[at..at + 4];
        let len = u32::from_le_bytes(b[at + 4..at + 8].try_into().ok()?) as usize;
        let body = b.get(at + 8..at + 8 + len)?;
        match id {
            b"fmt " => {
                let u16_at = |i: usize| u16::from_le_bytes([body[i], body[i + 1]]);
                if body.len() < 16 || u16_at(0) != 1 || u16_at(2) != 1 || u16_at(14) != 16 {
                    return None;
                }
                rate = u32::from_le_bytes(body[4..8].try_into().ok()?);
                fmt_ok = true;
            }
            b"data" if fmt_ok => {
                let s = body
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| i16::from_le_bytes(*c))
                    .collect();
                return Some((rate, s));
            }
            _ => {}
        }
        at += 8 + len + (len & 1);
    }
    None
}

/// A voice's clip of a call, as samples in -1 … 1.
type Clips = Vec<((Announcer, StartCall), Vec<f32>)>;

/// Every clip, decoded once.
fn clips() -> &'static Clips {
    static CLIPS: OnceLock<Clips> = OnceLock::new();
    CLIPS.get_or_init(|| {
        let mut out = Vec::new();
        for voice in [Announcer::Female, Announcer::Male] {
            for call in StartCall::ALL {
                let samples = bytes(voice, &call.clip())
                    .and_then(parse_wav)
                    .filter(|(rate, _)| *rate == CLIP_RATE)
                    .map(|(_, s)| s.iter().map(|&x| f32::from(x) / 32768.0).collect())
                    .unwrap_or_default();
                out.push(((voice, call), samples));
            }
        }
        out
    })
}

/// `voice`'s clip of `call` at [`CLIP_RATE`] (empty if missing).
pub fn clip(voice: Announcer, call: StartCall) -> &'static [f32] {
    clips()
        .iter()
        .find(|(k, _)| *k == (voice, call))
        .map_or(&[], |(_, s)| s.as_slice())
}

/// The clip's length (s).
pub fn clip_duration_s(voice: Announcer, call: StartCall) -> f32 {
    clip(voice, call).len() as f32 / CLIP_RATE as f32
}

/// The clip's sample at `t` s (linear between its samples; 0 outside).
pub fn clip_sample(voice: Announcer, call: StartCall, t: f32) -> f32 {
    let s = clip(voice, call);
    let x = t * CLIP_RATE as f32;
    if x < 0.0 {
        return 0.0;
    }
    let i = x as usize;
    match (s.get(i), s.get(i + 1)) {
        (Some(a), Some(b)) => a + (b - a) * (x - i as f32),
        (Some(a), None) => *a,
        _ => 0.0,
    }
}

/// How much of `mono` (at `rate` Hz, starting where the clip starts)
/// is `voice`'s clip of `call`: the normalised correlation over the
/// clip's length, 1 for the clip alone at any volume, near 0 for another
/// clip or silence. The apps' tests listen with it: what they render
/// for a second of the countdown must be that second's number in the
/// room's voice.
pub fn heard(mono: &[f32], rate: u32, voice: Announcer, call: StartCall) -> f32 {
    let n = ((clip_duration_s(voice, call) * rate as f32) as usize).min(mono.len());
    let (mut xy, mut xx, mut yy) = (0.0f64, 0.0f64, 0.0f64);
    for (k, &x) in mono[..n].iter().enumerate() {
        let y = clip_sample(voice, call, k as f32 / rate as f32);
        xy += f64::from(x) * f64::from(y);
        xx += f64::from(x) * f64::from(x);
        yy += f64::from(y) * f64::from(y);
    }
    if xx <= 0.0 || yy <= 0.0 {
        return 0.0;
    }
    (xy / (xx * yy).sqrt()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both voices have the full set: every call, a real clip of speech
    /// (a count under a second, so the next one is not run into).
    #[test]
    fn both_voices_have_the_full_clip_set() {
        for voice in [Announcer::Female, Announcer::Male] {
            for call in StartCall::ALL {
                let d = clip_duration_s(voice, call);
                assert!(d > 0.1, "{voice:?} {call:?}: {d} s");
                if let StartCall::Count(_) = call {
                    assert!(d < 1.0, "{voice:?} {call:?}: {d} s, longer than its second");
                } else {
                    assert!(d < 3.5, "{voice:?} {call:?}: {d} s");
                }
                let peak = clip(voice, call).iter().fold(0.0f32, |m, x| m.max(x.abs()));
                assert!(peak > 0.1, "{voice:?} {call:?}: silent ({peak})");
            }
        }
    }

    /// `heard` knows a clip from the other numbers and the other voice.
    #[test]
    fn heard_tells_the_clips_apart() {
        let rate = 48_000;
        let render = |v, c| -> Vec<f32> {
            let n = (clip_duration_s(v, c) * rate as f32) as usize;
            (0..n)
                .map(|k| 0.3 * clip_sample(v, c, k as f32 / rate as f32))
                .collect()
        };
        for voice in [Announcer::Female, Announcer::Male] {
            let other = match voice {
                Announcer::Female => Announcer::Male,
                Announcer::Male => Announcer::Female,
            };
            for n in 1..=10 {
                let c = StartCall::Count(n);
                let mono = render(voice, c);
                assert!(heard(&mono, rate, voice, c) > 0.99);
                assert!(heard(&mono, rate, other, c) < 0.5, "{voice:?} {n}");
                let next = StartCall::Count(n % 10 + 1);
                assert!(heard(&mono, rate, voice, next) < 0.5, "{voice:?} {n}");
            }
        }
        assert_eq!(
            heard(&[0.0; 4800], rate, Announcer::Male, StartCall::Go),
            0.0
        );
    }

    #[test]
    fn wav_parsing_refuses_other_files() {
        assert!(parse_wav(b"RIFF\0\0\0\0WAVEdata").is_none());
        assert!(parse_wav(b"not a wav file at all").is_none());
        let (rate, s) = parse_wav(bytes(Announcer::Male, "go").unwrap()).unwrap();
        assert_eq!(rate, CLIP_RATE);
        assert!(!s.is_empty());
    }
}
