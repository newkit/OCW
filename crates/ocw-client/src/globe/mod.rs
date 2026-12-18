//! The region picker's globe, Bevy-free (spec 4.7.4 *Region downloads*,
//! milestone R-3; Q2 (a): our own globe in the game, both apps, offline):
//!
//! - [`geo`]: the sphere maths,
//! - [`camera`]: the camera above a point, turning, zooming, picking
//!   (screen → lat / lon), projecting (lat / lon → screen), framing an
//!   area and the flight to it,
//! - [`natural_earth`]: the shipped Natural Earth land and borders and the
//!   land mask the sphere's texture is made of,
//! - [`mesh`]: the meshes as data (sphere, lines, fills, tiles, ribbon),
//! - [`view`]: what is shown and picked at a zoom, the names,
//! - [`roads`]: the name index's roads as lines by zoom (spec 3.2.1),
//! - [`Gesture`] and [`Globe`]: the pointer's drag / click / pinch and the
//!   camera with its flight – the state `ocw_ui::globe` drives.
//!
//! The selection it shares with the dropdowns (R-2) is
//! [`crate::region_selection`].

pub mod camera;
pub mod geo;
pub mod mesh;
pub mod names;
pub mod natural_earth;
pub mod roads;
pub mod view;

pub use camera::{Flight, GlobeCamera, Viewport};

/// A press that moves less than this is a click (pixels).
pub const CLICK_SLOP_PX: f64 = 6.0;
/// The zoom of one wheel notch (or line).
pub const WHEEL_ZOOM: f64 = 0.85;
/// The zoom per second of a full key press or trigger.
pub const KEY_ZOOM_PER_S: f64 = 0.25;

/// One pointer's press, drag and release: a drag turns the globe, a press
/// released where it started is a click (a pick).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Gesture {
    start: Option<[f64; 2]>,
    last: [f64; 2],
    dragged: bool,
}

impl Gesture {
    pub fn press(&mut self, at: [f64; 2]) {
        *self = Self {
            start: Some(at),
            last: at,
            dragged: false,
        };
    }

    pub fn is_down(&self) -> bool {
        self.start.is_some()
    }

    /// The pointer moved: the drag's delta since the last move (none
    /// within the click's slop, or when not pressed).
    pub fn move_to(&mut self, at: [f64; 2]) -> Option<[f64; 2]> {
        let start = self.start?;
        if !self.dragged {
            let d = ((at[0] - start[0]).powi(2) + (at[1] - start[1]).powi(2)).sqrt();
            if d < CLICK_SLOP_PX {
                return None;
            }
            self.dragged = true;
        }
        let delta = [at[0] - self.last[0], at[1] - self.last[1]];
        self.last = at;
        Some(delta)
    }

    /// Released: where the click was, unless it was a drag.
    pub fn release(&mut self, at: [f64; 2]) -> Option<[f64; 2]> {
        let was = *self;
        *self = Self::default();
        let start = was.start?;
        let d = ((at[0] - start[0]).powi(2) + (at[1] - start[1]).powi(2)).sqrt();
        (!was.dragged && d < CLICK_SLOP_PX).then_some(start)
    }

    /// Forgets a press (a second finger came: a pinch, not a click).
    pub fn cancel(&mut self) {
        *self = Self::default();
    }
}

/// The zoom of a pinch from `before` to `now` (the fingers' distance):
/// spreading them comes closer.
pub fn pinch_zoom(before: f64, now: f64) -> f64 {
    if before > 1.0 && now > 1.0 {
        before / now
    } else {
        1.0
    }
}

/// The camera and its flight.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Globe {
    pub camera: GlobeCamera,
    pub flight: Option<Flight>,
}

impl Globe {
    /// Flies to `to` (a new flight replaces one under way).
    pub fn fly_to(&mut self, to: GlobeCamera) {
        self.flight = Some(Flight::new(self.camera, to));
    }

    /// Jumps to `to`.
    pub fn jump_to(&mut self, to: GlobeCamera) {
        self.flight = None;
        self.camera = to;
    }

    /// The rider takes over: a flight under way stops where it is.
    pub fn take_over(&mut self) -> &mut GlobeCamera {
        self.flight = None;
        &mut self.camera
    }

    /// Advances the flight by `dt` seconds.
    pub fn step(&mut self, dt: f64) {
        if let Some(f) = self.flight.as_mut() {
            let (c, done) = f.step(dt);
            self.camera = c;
            if done {
                self.flight = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_versus_drag() {
        let mut g = Gesture::default();
        g.press([100.0, 100.0]);
        assert_eq!(g.move_to([102.0, 101.0]), None);
        assert_eq!(g.release([103.0, 101.0]), Some([100.0, 100.0]));
        g.press([100.0, 100.0]);
        assert_eq!(g.move_to([120.0, 100.0]), Some([20.0, 0.0]));
        assert_eq!(g.move_to([125.0, 90.0]), Some([5.0, -10.0]));
        assert_eq!(g.release([125.0, 90.0]), None);
        assert_eq!(g.move_to([1.0, 1.0]), None, "not pressed");
        g.press([5.0, 5.0]);
        g.cancel();
        assert_eq!(g.release([5.0, 5.0]), None);
        assert!(pinch_zoom(100.0, 200.0) < 1.0);
        assert_eq!(pinch_zoom(0.0, 200.0), 1.0);
    }

    #[test]
    fn flights_end_and_hand_over() {
        let mut g = Globe::default();
        let to = GlobeCamera::new(28.3, -16.6, 90.0);
        g.fly_to(to);
        for _ in 0..400 {
            g.step(1.0 / 60.0);
        }
        assert!(g.flight.is_none());
        assert_eq!(g.camera, to);
        g.fly_to(GlobeCamera::default());
        g.step(0.1);
        let here = g.camera;
        g.take_over().zoom(0.5);
        assert!(g.flight.is_none());
        assert!((g.camera.altitude_km - here.altitude_km * 0.5).abs() < 1e-9);
    }
}
