//! The ride's climbing (spec 3.2 *Navigation map*, *Climbing next to the
//! distance*): the elevation gain and loss along the altitudes the rider
//! actually rode, counted with a small hysteresis so the ups and downs of
//! a flat road do not add up. One implementation for the HUD's live
//! "↑ 1234 m" (`ocw_client`, every physics step) and the FIT file's total
//! ascent ([`crate::Summary`], over the 1 s records), so the two agree.

/// A change of direction counts only after this net change (m): a road
/// that wobbles by less adds nothing, a climb counts all of its height.
pub const ASCENT_HYSTERESIS_M: f64 = 2.0;
/// A step whose altitude changes by more than this grade of the distance
/// ridden plus [`ASCENT_JUMP_SLACK_M`] is a jump (a teleport, a restart,
/// the landing after a flight), not climbing: it is not counted.
pub const ASCENT_JUMP_GRADE: f64 = 0.5;
/// See [`ASCENT_JUMP_GRADE`] (m).
pub const ASCENT_JUMP_SLACK_M: f64 = 5.0;

/// Which way the road went last (beyond the hysteresis).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Trend {
    #[default]
    Level,
    Up,
    Down,
}

/// Elevation gain and loss with hysteresis: while climbing every new high
/// point adds its height over the last one; the climb ends only once the
/// road has dropped [`ASCENT_HYSTERESIS_M`] below its top (and the same
/// downwards). At the start either way needs that much to count.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Ascent {
    /// The extreme of the current trend (or the start of a level stretch).
    reference: Option<f64>,
    /// The last altitude pushed (for the jump check).
    last: Option<f64>,
    trend: Trend,
    gain_m: f64,
    loss_m: f64,
}

impl Ascent {
    pub fn new() -> Self {
        Self::default()
    }

    /// The elevation gain so far (m).
    pub fn gain_m(&self) -> f64 {
        self.gain_m
    }

    /// The elevation loss so far (m).
    pub fn loss_m(&self) -> f64 {
        self.loss_m
    }

    /// Starts over (a new ride, a restart).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The rider jumped to `altitude_m` (a teleport): counted from there,
    /// the step itself is not.
    pub fn rebase(&mut self, altitude_m: f64) {
        self.reference = Some(altitude_m);
        self.last = Some(altitude_m);
        self.trend = Trend::Level;
    }

    /// The next altitude, after riding `ridden_m` since the last one (the
    /// distance credited; 0 for a teleport): a step steeper than a jump
    /// ([`ASCENT_JUMP_GRADE`]) rebases instead of counting.
    pub fn step(&mut self, altitude_m: f64, ridden_m: f64) {
        if !altitude_m.is_finite() {
            return;
        }
        let Some(last) = self.last else {
            self.rebase(altitude_m);
            return;
        };
        let limit = ASCENT_JUMP_GRADE * ridden_m.max(0.0) + ASCENT_JUMP_SLACK_M;
        if (altitude_m - last).abs() > limit {
            self.rebase(altitude_m);
            return;
        }
        self.push(altitude_m);
    }

    /// The next altitude, without the jump check.
    pub fn push(&mut self, altitude_m: f64) {
        if !altitude_m.is_finite() {
            return;
        }
        self.last = Some(altitude_m);
        let Some(r) = self.reference else {
            self.reference = Some(altitude_m);
            return;
        };
        // A hair's margin: a climb of exactly the hysteresis counts.
        let h = ASCENT_HYSTERESIS_M - 1e-9;
        match self.trend {
            Trend::Up if altitude_m > r => {
                self.gain_m += altitude_m - r;
                self.reference = Some(altitude_m);
            }
            Trend::Down if altitude_m < r => {
                self.loss_m += r - altitude_m;
                self.reference = Some(altitude_m);
            }
            Trend::Up | Trend::Level if altitude_m <= r - h => {
                self.loss_m += r - altitude_m;
                self.reference = Some(altitude_m);
                self.trend = Trend::Down;
            }
            Trend::Down | Trend::Level if altitude_m >= r + h => {
                self.gain_m += altitude_m - r;
                self.reference = Some(altitude_m);
                self.trend = Trend::Up;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds `alts` one metre of road apart.
    fn ride(alts: impl IntoIterator<Item = f64>) -> Ascent {
        let mut a = Ascent::new();
        for x in alts {
            a.step(x, 10.0);
        }
        a
    }

    #[test]
    fn a_climb_counts_its_height_and_a_descent_its_drop() {
        // Up 100 m in 0.5 m steps, down 60 m, up 30 m.
        let up = (0..=200).map(|i| 400.0 + i as f64 * 0.5);
        let down = (1..=120).map(|i| 500.0 - i as f64 * 0.5);
        let up2 = (1..=60).map(|i| 440.0 + i as f64 * 0.5);
        let a = ride(up.chain(down).chain(up2));
        assert!((a.gain_m() - 130.0).abs() < 1e-9, "{}", a.gain_m());
        assert!((a.loss_m() - 60.0).abs() < 1e-9, "{}", a.loss_m());
    }

    #[test]
    fn flat_noise_adds_nothing() {
        // ±0.8 m of noise over 5 km of flat road.
        let noise = (0..5000).map(|i| 300.0 + 0.8 * ((i as f64) * 1.7).sin());
        let a = ride(noise);
        assert!(a.gain_m() < 1.0 && a.loss_m() < 1.0, "{a:?}");
        // The same noise on a climb: the climb's height, give or take it.
        let climb = (0..5000).map(|i| 300.0 + i as f64 * 0.05 + 0.8 * ((i as f64) * 1.7).sin());
        let a = ride(climb);
        assert!((a.gain_m() - 250.0).abs() < 2.0, "{}", a.gain_m());
    }

    #[test]
    fn small_bumps_below_the_hysteresis_do_not_count() {
        // 1.5 m bumps up and down, again and again.
        let bumps = (0..100).map(|i| if i % 2 == 0 { 200.0 } else { 201.5 });
        assert_eq!(ride(bumps).gain_m(), 0.0);
        // A climb of exactly the hysteresis counts.
        assert!((ride([200.0, 201.0, 202.0]).gain_m() - 2.0).abs() < 1e-9);
    }

    #[test]
    fn jumps_and_restarts_are_not_climbing() {
        let mut a = ride((0..=20).map(|i| 100.0 + i as f64));
        assert!((a.gain_m() - 20.0).abs() < 1e-9);
        // A teleport 300 m up (nothing ridden): not counted.
        a.step(420.0, 0.0);
        assert!((a.gain_m() - 20.0).abs() < 1e-9);
        a.step(423.0, 10.0);
        assert!((a.gain_m() - 23.0).abs() < 1e-9);
        // Steep but ridden (a 30 % wall over 10 m) counts.
        a.step(426.0, 10.0);
        assert!((a.gain_m() - 26.0).abs() < 1e-9);
        // An explicit rebase and a reset.
        a.rebase(50.0);
        a.push(53.0);
        assert!((a.gain_m() - 29.0).abs() < 1e-9);
        a.reset();
        assert_eq!(a, Ascent::new());
        a.step(f64::NAN, 1.0);
        assert_eq!(a, Ascent::new());
    }
}
