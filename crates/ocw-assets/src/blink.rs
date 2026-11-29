//! Blinking (spec 14 Phase 4, 4N *Faces*, Q33 (b)): near riders blink –
//! the upper lid closes for about a tenth of a second every 3 – 6 s,
//! seeded per rider so a group does not blink in step, and only within
//! [`NEAR_M`] of the camera (the character editor, the mirror, close-ups,
//! photos). The renderer turns each eye's blink lid
//! (`crate::rider::FaceNodes::lids`) by
//! [`crate::rider::blink_lid_rotation`] of [`closed`]; beyond
//! [`NEAR_M`] the lids stay open and cost nothing.
//!
//! The blinks are a pure function of the rider's seed and the time, so a
//! frame at the same time shows the same eyes on every machine, in every
//! capture and every test: the time is cut into windows of
//! [`WINDOW_S`], each with one blink at a seeded moment in its first
//! [`JITTER_S`] – two blinks are therefore between `WINDOW_S − JITTER_S`
//! and `WINDOW_S + JITTER_S` apart (3 – 6 s). Pure and Bevy-free; looks
//! only.

/// Blinks only this close to the camera (m).
pub const NEAR_M: f32 = 6.0;
/// One blink per window (s), at a moment in the window's first
/// [`JITTER_S`].
pub const WINDOW_S: f64 = 4.5;
pub const JITTER_S: f64 = 1.5;
/// A blink: the lid closes in [`CLOSE_S`], stays shut for [`SHUT_S`] and
/// opens in [`OPEN_S`] – about a tenth of a second in all.
pub const CLOSE_S: f64 = 0.035;
pub const SHUT_S: f64 = 0.015;
pub const OPEN_S: f64 = 0.055;
/// The whole blink (s).
pub const BLINK_S: f64 = CLOSE_S + SHUT_S + OPEN_S;

/// A number 0 … 1 from `seed` and `n` (splitmix-like; the same on every
/// machine).
fn hash(seed: u32, n: i64) -> f64 {
    let mut x = (u64::from(seed) << 32) ^ (n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// The windows' offset for rider `seed` (s): riders' windows do not
/// start together.
fn phase(seed: u32) -> f64 {
    hash(seed, -1) * WINDOW_S
}

/// When rider `seed`'s blink of window `n` starts (s).
pub fn blink_start(seed: u32, n: i64) -> f64 {
    n as f64 * WINDOW_S - phase(seed) + hash(seed, n) * JITTER_S
}

/// How far a lid is closed `since` seconds into a blink (0 open … 1
/// shut), eased.
pub fn profile(since: f64) -> f32 {
    let ease = |x: f64| {
        let x = x.clamp(0.0, 1.0);
        (x * x * (3.0 - 2.0 * x)) as f32
    };
    if since < 0.0 || since >= BLINK_S {
        0.0
    } else if since < CLOSE_S {
        ease(since / CLOSE_S)
    } else if since < CLOSE_S + SHUT_S {
        1.0
    } else {
        1.0 - ease((since - CLOSE_S - SHUT_S) / OPEN_S)
    }
}

/// How far rider `seed`'s eyes are closed at time `t` (s; 0 open … 1
/// shut).
pub fn closed(seed: u32, t: f64) -> f32 {
    let n = ((t + phase(seed)) / WINDOW_S).floor() as i64;
    // This window's blink, or the last one's running into it.
    [n, n - 1]
        .into_iter()
        .map(|k| profile(t - blink_start(seed, k)))
        .fold(0.0, f32::max)
}

/// The blink as shown: [`closed`] for a rider `distance` metres from the
/// camera, open beyond [`NEAR_M`].
pub fn shown(seed: u32, t: f64, distance: f32) -> f32 {
    if distance <= NEAR_M {
        closed(seed, t)
    } else {
        0.0
    }
}

/// The seed of rider `id`'s blinks.
pub fn seed(id: u32) -> u32 {
    id.wrapping_mul(0x85EB_CA6B) ^ 0xC2B2_AE35
}

/// What a scene or test asks of the blinks (the `blink` console command):
/// as scheduled, never (open eyes: screenshots are taken with it, so no
/// picture catches a half-closed eye by accident) or held at a share.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Control {
    #[default]
    Auto,
    Open,
    Held(f32),
}

impl Control {
    /// How far rider `seed`'s eyes are closed at `t`, `distance` metres
    /// from the camera.
    pub fn closed(self, seed: u32, t: f64, distance: f32) -> f32 {
        match self {
            Control::Auto => shown(seed, t, distance),
            Control::Open => 0.0,
            Control::Held(k) if distance <= NEAR_M => k.clamp(0.0, 1.0),
            Control::Held(_) => 0.0,
        }
    }

    /// `auto`, `off` / `open`, `closed` or a share 0 … 1.
    pub fn parse(s: &str) -> Option<Control> {
        match s.trim() {
            "auto" | "on" => Some(Control::Auto),
            "off" | "open" => Some(Control::Open),
            "closed" | "shut" => Some(Control::Held(1.0)),
            v => v
                .parse::<f32>()
                .ok()
                .filter(|k| (0.0..=1.0).contains(k))
                .map(Control::Held),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The blinks' times for `seed` over `span` seconds (each blink's
    /// start, found by sampling at 5 ms).
    fn starts(seed: u32, span: f64) -> Vec<f64> {
        let mut out = Vec::new();
        let mut was = 0.0;
        let mut t = 0.0;
        while t < span {
            let c = closed(seed, t);
            if c > 0.0 && was == 0.0 {
                out.push(t);
            }
            was = c;
            t += 0.005;
        }
        out
    }

    /// Every rider blinks every 3 – 6 s, each blink about a tenth of a
    /// second (closed fully in its middle), for any seed.
    #[test]
    fn blinks_come_every_three_to_six_seconds_and_last_a_tenth() {
        for id in [0u32, 1, 2, 7, 42, 1_000, 65_535, u32::MAX] {
            let s = seed(id);
            let at = starts(s, 600.0);
            assert!((95..=205).contains(&at.len()), "{id}: {}", at.len());
            for w in at.windows(2) {
                let gap = w[1] - w[0];
                assert!((2.99..=6.01).contains(&gap), "{id}: {gap} s");
            }
            // The mean near 4.5 s, and both ends of the range used.
            let gaps: Vec<f64> = at.windows(2).map(|w| w[1] - w[0]).collect();
            let mean = gaps.iter().sum::<f64>() / gaps.len() as f64;
            assert!((4.2..4.8).contains(&mean), "{id}: {mean}");
            assert!(gaps.iter().any(|g| *g < 3.8) && gaps.iter().any(|g| *g > 5.2));
            // Each blink: shut at its middle, open again within 0.11 s.
            for t0 in at.iter().take(20) {
                let start = *t0 - 0.005;
                assert!(closed(s, start + CLOSE_S + SHUT_S / 2.0) > 0.95, "{id}");
                assert_eq!(closed(s, start + BLINK_S + 0.006), 0.0, "{id}");
                let open_for = (0..40)
                    .filter(|k| closed(s, start + *k as f64 * 0.005) > 0.0)
                    .count() as f64
                    * 0.005;
                assert!((0.08..=0.115).contains(&open_for), "{id}: {open_for}");
            }
        }
        assert!((0.09..=0.11).contains(&BLINK_S));
        assert_eq!(profile(-0.01), 0.0);
        assert_eq!(profile(CLOSE_S + 0.005), 1.0);
    }

    /// A group does not blink in step: riders' blinks fall at different
    /// times, and the eyes are open most of the time (a blink is about 2 %
    /// of it).
    #[test]
    fn riders_blink_out_of_step() {
        let a = starts(seed(1), 120.0);
        let b = starts(seed(2), 120.0);
        let together = a
            .iter()
            .filter(|t| b.iter().any(|u| (*t - u).abs() < 0.15))
            .count();
        assert!(together * 4 < a.len(), "{together} of {}", a.len());
        let shut = (0..60_000)
            .filter(|k| closed(seed(3), *k as f64 * 0.002) > 0.0)
            .count();
        assert!((600..1_500).contains(&shut), "{shut}");
        // The same frame shows the same eyes every time.
        for t in [0.0, 1.234, 77.7, 1.0e5] {
            assert_eq!(closed(seed(9), t), closed(seed(9), t));
        }
    }

    /// Only near riders blink: beyond 6 m the eyes stay open, whatever
    /// the time; the controls hold them open or at a share (near only).
    #[test]
    fn no_blink_beyond_six_metres() {
        let s = seed(5);
        let t = starts(s, 20.0)[0] + CLOSE_S + 0.005;
        assert!(shown(s, t, 0.75) > 0.95);
        assert!(shown(s, t, NEAR_M) > 0.95);
        assert_eq!(shown(s, t, NEAR_M + 0.01), 0.0);
        assert_eq!(shown(s, t, 40.0), 0.0);
        assert_eq!(Control::Open.closed(s, t, 0.75), 0.0);
        assert_eq!(Control::Held(0.5).closed(s, 0.0, 1.0), 0.5);
        assert_eq!(Control::Held(0.5).closed(s, 0.0, 10.0), 0.0);
        assert_eq!(Control::Auto.closed(s, t, 1.0), shown(s, t, 1.0));
        assert_eq!(Control::parse("off"), Some(Control::Open));
        assert_eq!(Control::parse("auto"), Some(Control::Auto));
        assert_eq!(Control::parse("0.5"), Some(Control::Held(0.5)));
        assert_eq!(Control::parse("closed"), Some(Control::Held(1.0)));
        assert_eq!(Control::parse("2"), None);
        assert_eq!(Control::parse("wink"), None);
    }
}
