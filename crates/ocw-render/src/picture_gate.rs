//! Pictures and videos of automated runs (`--screenshot`, `--capture`,
//! `--at S=screenshot …`; spec 11.4) wait here until the indirect light is
//! there: the light grid ([`crate::light_grid`]) is measured in the first
//! seconds of a ride, and a picture from before shows the hemisphere light
//! instead, sometimes the one, sometimes the other. One place for all of
//! them: whoever is about to take a picture asks [`PictureGate::ask`] and
//! holds its own clock while the answer is no. After [`LIMIT_S`] the picture
//! is taken anyway and the log says that its light is not the grid's.
//!
//! Photos a rider takes do not wait.

use bevy::prelude::*;

use crate::light_grid::GridLight;

/// A picture waits at most this long (s, real time).
pub const LIMIT_S: f64 = 90.0;
/// How the message begins when it was too long (`drive.sh` looks for it).
pub const WITHOUT: &str = "picture without the light grid";

/// Whether a picture taken now has the light it should have.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct PictureGate {
    ready: bool,
    /// The limit is over; until the light is there after all.
    late: bool,
    /// Somebody wants a picture in this frame.
    asked: bool,
    waited_s: f64,
}

/// What a frame brought.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Said {
    Nothing,
    /// The pictures waited this long (s).
    Waited(f64),
    TooLate,
}

impl PictureGate {
    fn open(&self) -> bool {
        self.ready || self.late
    }

    /// Asks for a picture in this frame: true, or it has to wait (ask again
    /// in the next one).
    pub fn ask(&mut self) -> bool {
        self.asked = true;
        self.open()
    }

    /// Somebody asked in this frame and has to wait: a run's clocks stand.
    pub fn holds(&self) -> bool {
        self.asked && !self.open()
    }

    /// The next frame begins, `dt` seconds after the last.
    fn frame(&mut self, ready: bool, dt: f64) -> Said {
        let held = self.holds();
        self.asked = false;
        self.ready = ready;
        if ready {
            self.late = false;
            let waited = std::mem::take(&mut self.waited_s);
            return if held && waited > 0.0 {
                Said::Waited(waited)
            } else {
                Said::Nothing
            };
        }
        if held {
            self.waited_s += dt;
            if self.waited_s >= LIMIT_S {
                self.late = true;
                return Said::TooLate;
            }
        }
        Said::Nothing
    }
}

fn tick(mut gate: ResMut<PictureGate>, mut grid: Option<ResMut<GridLight>>, time: Res<Time<Real>>) {
    if let Some(grid) = &mut grid {
        grid.hurry(gate.holds());
    }
    let ready = grid.as_deref().is_none_or(GridLight::in_pictures);
    match gate.frame(ready, time.delta_secs_f64()) {
        Said::Nothing => {}
        Said::Waited(s) => info!("the picture waited {s:.1} s for the light grid"),
        Said::TooLate => warn!(
            "{WITHOUT}: not there after {LIMIT_S:.0} s ({})",
            grid.map(|g| g.status()).unwrap_or_default()
        ),
    }
}

pub struct PictureGatePlugin;

impl Plugin for PictureGatePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PictureGate>().add_systems(First, tick);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_waits_for_the_light() {
        let mut g = PictureGate::default();
        assert_eq!(g.frame(false, 0.1), Said::Nothing);
        // Nobody asks: nothing waits, however long it takes.
        assert!(!g.holds());
        for _ in 0..2000 {
            assert_eq!(g.frame(false, 0.1), Said::Nothing);
        }
        for _ in 0..10 {
            assert!(!g.ask());
            assert!(g.holds());
            assert_eq!(g.frame(false, 0.1), Said::Nothing);
        }
        assert!(!g.ask());
        assert!(matches!(g.frame(true, 0.1), Said::Waited(s) if (s - 1.0).abs() < 1e-6));
        assert!(g.ask() && !g.holds());
        assert_eq!(g.frame(true, 0.1), Said::Nothing);
    }

    #[test]
    fn it_does_not_wait_for_ever_and_says_so_once() {
        let mut g = PictureGate::default();
        g.frame(false, 0.0);
        let mut said = 0;
        let mut frames = 0;
        while !g.ask() {
            said += i32::from(g.frame(false, 1.0) == Said::TooLate);
            frames += 1;
            assert!(frames < 200);
        }
        assert_eq!((said, frames), (1, LIMIT_S as i32));
        // The next picture does not wait again …
        g.frame(false, 1.0);
        assert!(g.ask());
        // … but after the light was there, another place is waited for.
        g.frame(true, 1.0);
        g.frame(false, 1.0);
        assert!(!g.ask());
    }
}
