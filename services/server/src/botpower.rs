//! The average power the server's bots ride at (decision of 2026-12-13:
//! `bots.power_min` / `bots.power_max` / `bots.power_spread`; spec 14
//! Phase 12 *Bots' power range*).
//!
//! Each bot has one average power inside `min_w ..= max_w`: either drawn
//! at random (seeded, so the same seed and bot number always give the same
//! power) or spread evenly over the range. The bots' small variation
//! around the average is the session's own and unchanged.

/// Lowest and highest allowed average power (W).
pub const BOT_POWER_LIMIT_W: f64 = 1500.0;

/// How the bots' powers are spread over the range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotSpread {
    /// Each bot drawn uniformly at random from the range (seeded).
    #[default]
    Random,
    /// Evenly: bot `i` of `n` rides at `min + (max - min) * i / (n - 1)`.
    Even,
}

impl BotSpread {
    /// `random` or `even` (as in the setting and `--bot-spread`).
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "random" => Some(Self::Random),
            "even" => Some(Self::Even),
            _ => None,
        }
    }
}

/// The bots' power range and how they are spread over it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BotPower {
    pub min_w: f64,
    pub max_w: f64,
    pub spread: BotSpread,
    /// Seed of the random spread.
    pub seed: u64,
}

impl Default for BotPower {
    /// 50 - 400 W, random.
    fn default() -> Self {
        Self {
            min_w: 50.0,
            max_w: 400.0,
            spread: BotSpread::Random,
            seed: 0x0C1E_B075,
        }
    }
}

impl BotPower {
    pub fn new(min_w: f64, max_w: f64, spread: BotSpread) -> Self {
        Self {
            min_w,
            max_w,
            spread,
            ..Self::default()
        }
        .normalized()
    }

    /// Both ends inside 0 ..= [`BOT_POWER_LIMIT_W`] and in order (a
    /// minimum above the maximum swaps them).
    pub fn normalized(mut self) -> Self {
        let clamp = |w: f64| {
            if w.is_finite() {
                w.clamp(0.0, BOT_POWER_LIMIT_W)
            } else {
                0.0
            }
        };
        self.min_w = clamp(self.min_w);
        self.max_w = clamp(self.max_w);
        if self.min_w > self.max_w {
            std::mem::swap(&mut self.min_w, &mut self.max_w);
        }
        self
    }

    /// `"50-400"` (or `"50..400"`, `"50 400"`) as the two ends, swapped
    /// when reversed; `None` when it is not two numbers.
    pub fn parse_range(s: &str) -> Option<(f64, f64)> {
        let t = s.replace("..", "-");
        let mut parts = t
            .split(['-', ' ', ','])
            .filter(|p| !p.is_empty())
            .map(|p| p.parse::<f64>().ok());
        let (a, b) = (parts.next()??, parts.next()??);
        if parts.next().is_some() || !a.is_finite() || !b.is_finite() {
            return None;
        }
        let r = Self::new(a, b, BotSpread::Random);
        Some((r.min_w, r.max_w))
    }

    /// Average power of bot `i` (0-based) of `n`.
    pub fn power_w(&self, i: u32, n: u32) -> f64 {
        let r = self.normalized();
        let span = r.max_w - r.min_w;
        match r.spread {
            BotSpread::Even => {
                if n <= 1 {
                    // One bot: the middle of the range.
                    r.min_w + span / 2.0
                } else {
                    r.min_w + span * f64::from(i.min(n - 1)) / f64::from(n - 1)
                }
            }
            BotSpread::Random => r.min_w + span * unit(r.seed, i),
        }
    }
}

/// A repeatable number in [0, 1) for a seed and a bot number.
fn unit(seed: u64, i: u32) -> f64 {
    let mut x = seed ^ (u64::from(i) + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_50_to_400_random() {
        let d = BotPower::default();
        assert_eq!(
            (d.min_w, d.max_w, d.spread),
            (50.0, 400.0, BotSpread::Random)
        );
    }

    #[test]
    fn even_spacing_is_exact() {
        let p = BotPower::new(50.0, 150.0, BotSpread::Even);
        let v: Vec<f64> = (0..5).map(|i| p.power_w(i, 5)).collect();
        assert_eq!(v, vec![50.0, 75.0, 100.0, 125.0, 150.0]);
        assert_eq!(p.power_w(0, 1), 100.0, "one bot: the middle");
        let p = BotPower::new(0.0, 100.0, BotSpread::Even);
        assert_eq!(p.power_w(1, 3), 50.0);
    }

    #[test]
    fn random_stays_in_range_and_is_stable() {
        let p = BotPower::new(50.0, 150.0, BotSpread::Random);
        let a: Vec<f64> = (0..50).map(|i| p.power_w(i, 50)).collect();
        assert!(a.iter().all(|w| (50.0..=150.0).contains(w)));
        // A bot keeps its power whatever the field size; same seed, same field.
        let b: Vec<f64> = (0..50).map(|i| p.power_w(i, 10)).collect();
        assert_eq!(a, b);
        // They are not all the same, and another seed differs.
        assert!(a.windows(2).any(|w| w[0] != w[1]));
        let q = BotPower { seed: 7, ..p };
        assert_ne!(a[3], q.power_w(3, 50));
    }

    #[test]
    fn min_above_max_is_swapped_and_limits_clamp() {
        let p = BotPower::new(400.0, 50.0, BotSpread::Even);
        assert_eq!((p.min_w, p.max_w), (50.0, 400.0));
        let p = BotPower::new(-20.0, 99999.0, BotSpread::Even);
        assert_eq!((p.min_w, p.max_w), (0.0, BOT_POWER_LIMIT_W));
        assert_eq!(BotPower::parse_range("300-100"), Some((100.0, 300.0)));
        assert_eq!(BotPower::parse_range("50..150"), Some((50.0, 150.0)));
        assert_eq!(BotPower::parse_range("abc"), None);
        assert_eq!(BotPower::parse_range("50"), None);
        assert_eq!(BotSpread::parse("EVEN"), Some(BotSpread::Even));
        assert_eq!(BotSpread::parse("x"), None);
    }
}
