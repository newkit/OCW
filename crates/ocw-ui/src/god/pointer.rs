//! Looking around with the free pointer (spec §14 Phase 13B *The pointer
//! is never caught*), pure: the pointer stays visible, may leave the
//! window at any time and is never locked, confined or hidden. The view
//! follows the pointer's own way over the window, without a button:
//!
//! - **the pointer's positions**, not the mouse's raw counts: what turns
//!   the view is what the rider sees the pointer do, on every platform
//!   alike (a remote desktop's or a tablet's raw counts are places, not
//!   ways). The first place after the pointer came into the window only
//!   sets the start, so nothing jumps;
//! - **at an edge** the pointer cannot go on: while the mouse is still
//!   pushed that way (its raw motion arrives, e.g. in fullscreen), that
//!   motion turns the view on;
//! - **where no motion arrives at an edge** (browsers) the view turns
//!   gently while the pointer rests at the very edge, at most
//!   [`EDGE_TURN_MAX_PX`] per visit – a pointer parked in a corner does not
//!   turn the view for ever;
//! - **with the left button held** the drag goes on outside the window.

use bevy::math::Vec2;

/// The pointer is at an edge this close to it (logical px).
pub const EDGE_PX: f32 = 2.0;
/// It rests there this long before the gentle turn begins (s): a pointer
/// on its way out of the window does not turn the view.
pub const EDGE_REST_S: f32 = 0.25;
/// The gentle turn (logical px of pointer movement per second; × 0.005
/// rad: 46° a second).
pub const EDGE_TURN_PX_S: f32 = 160.0;
/// … and at most this much per visit to the edge (half a turn).
pub const EDGE_TURN_MAX_PX: f32 = (std::f64::consts::PI / super::input::LOOK_RAD_PER_PX) as f32;
/// The most the mouse's raw motion turns in a frame at an edge (px).
pub const RAW_MAX_PX: f32 = 200.0;

/// What the frame says about the pointer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    /// The pointer's places this frame (logical px of the window, in
    /// order).
    pub moves: Vec<Vec2>,
    /// It left the window during the frame …
    pub left: bool,
    /// … and is over it at the frame's end.
    pub over: bool,
    /// The left button is held: the drag goes on outside.
    pub held: bool,
    /// The window has the keyboard focus.
    pub focused: bool,
    /// The mouse's raw motion.
    pub raw: Vec2,
    /// The window's size (logical px).
    pub size: Vec2,
    /// The flight has the pointer (no menu, console or finger).
    pub enabled: bool,
    /// A browser: no motion arrives at an edge.
    pub browser: bool,
    pub dt: f32,
}

/// Follows the pointer over the frames, also outside the flight (so a
/// flight's or a closed menu's first frame has a start to count from).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PointerLook {
    /// The last place; `None`: not over the window.
    last: Option<Vec2>,
    focused: bool,
    /// Raw motion arrives on this system.
    raw_seen: bool,
    /// How long it has rested at the edge (s), and turned there (px).
    rest_s: f32,
    turned: f32,
}

impl PointerLook {
    /// The pointer's way this frame (logical px, right and down) for the
    /// view.
    pub fn step(&mut self, f: &Frame) -> Vec2 {
        self.raw_seen |= f.raw != Vec2::ZERO;
        let came_to_focus = f.focused && !self.focused;
        self.focused = f.focused;
        if f.left && !f.held {
            // Out, perhaps in again elsewhere: a new start.
            self.last = f.moves.last().copied().filter(|_| f.over);
            self.leave_edge();
            return Vec2::ZERO;
        }
        let mut way = Vec2::ZERO;
        for &p in &f.moves {
            if let Some(l) = self.last {
                way += p - l;
            }
            self.last = Some(p);
        }
        let outside =
            |p: Vec2| p.x < 0.0 || p.y < 0.0 || p.x > f.size.x.max(1.0) || p.y > f.size.y.max(1.0);
        if !f.held && self.last.is_some_and(outside) {
            // A drag ended outside the window.
            self.last = None;
        }
        let Some(at) = self.last.filter(|_| f.enabled && !came_to_focus) else {
            self.leave_edge();
            return Vec2::ZERO;
        };
        if !f.focused {
            self.leave_edge();
            return way;
        }
        // −1 / 1 at the left (top) / right (bottom) edge or past it.
        let edge =
            |p: f32, size: f32| f32::from(i8::from(p >= size - EDGE_PX) - i8::from(p < EDGE_PX));
        let stuck = Vec2::new(
            if way.x == 0.0 {
                edge(at.x, f.size.x)
            } else {
                0.0
            },
            if way.y == 0.0 {
                edge(at.y, f.size.y)
            } else {
                0.0
            },
        );
        if stuck == Vec2::ZERO {
            // A move along the edge keeps the visit; one off it ends it.
            if edge(at.x, f.size.x) == 0.0 && edge(at.y, f.size.y) == 0.0 {
                self.leave_edge();
            }
            return way;
        }
        let push = (f.raw * stuck).max(Vec2::ZERO).min(Vec2::splat(RAW_MAX_PX)) * stuck;
        if push != Vec2::ZERO {
            return way + push;
        }
        if f.browser || !self.raw_seen {
            self.rest_s += f.dt;
            if self.rest_s > EDGE_REST_S && self.turned < EDGE_TURN_MAX_PX {
                let turn = EDGE_TURN_PX_S * f.dt;
                self.turned += turn;
                way += stuck * turn;
            }
        }
        way
    }

    fn leave_edge(&mut self) {
        self.rest_s = 0.0;
        self.turned = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(1280.0, 720.0);

    fn frame(moves: &[Vec2]) -> Frame {
        Frame {
            moves: moves.to_vec(),
            over: true,
            focused: true,
            size: SIZE,
            enabled: true,
            dt: 0.02,
            ..Default::default()
        }
    }

    fn at(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    /// Placed at `p`, focused.
    fn placed(p: Vec2) -> PointerLook {
        let mut l = PointerLook::default();
        l.step(&frame(&[]));
        assert_eq!(l.step(&frame(&[p])), Vec2::ZERO, "the first place");
        l
    }

    #[test]
    fn the_view_follows_the_pointers_way_and_never_jumps() {
        let mut l = placed(at(100.0, 100.0));
        assert_eq!(
            l.step(&frame(&[at(103.0, 100.0), at(105.0, 92.0)])),
            at(5.0, -8.0)
        );
        // The raw counts of the same movement are not added.
        let raw = Frame {
            raw: at(9.0, 9.0),
            ..frame(&[at(106.0, 93.0)])
        };
        assert_eq!(l.step(&raw), at(1.0, 1.0));
        // Out and in again elsewhere, also within a frame.
        let out = Frame {
            left: true,
            over: false,
            ..frame(&[at(1.0, 93.0)])
        };
        assert_eq!(l.step(&out), Vec2::ZERO);
        assert_eq!(l.step(&frame(&[at(900.0, 500.0)])), Vec2::ZERO);
        let through = Frame {
            left: true,
            ..frame(&[at(20.0, 30.0)])
        };
        assert_eq!(l.step(&through), Vec2::ZERO);
        assert_eq!(l.step(&frame(&[at(21.0, 30.0)])), at(1.0, 0.0));
        // Behind a menu it moves on unseen; closing it does not jump.
        let menu = Frame {
            enabled: false,
            ..frame(&[at(700.0, 600.0)])
        };
        assert_eq!(l.step(&menu), Vec2::ZERO);
        assert_eq!(l.step(&frame(&[at(700.0, 599.0)])), at(0.0, -1.0));
        // Without the focus the pointer over the window still looks; the
        // frame the focus comes back in counts nothing.
        let other = Frame {
            focused: false,
            ..frame(&[at(705.0, 599.0)])
        };
        assert_eq!(l.step(&other), at(5.0, 0.0));
        assert_eq!(l.step(&frame(&[at(300.0, 1.0)])), Vec2::ZERO);
        assert_eq!(l.step(&frame(&[at(301.0, 5.0)])), at(1.0, 4.0));
    }

    /// In fullscreen the pointer stops at the screen's edge; the mouse
    /// pushed on turns on, only that way, and not once it stops.
    #[test]
    fn a_mouse_pushed_against_an_edge_turns_on() {
        for (p, push) in [
            (at(640.0, 0.0), at(0.0, -7.0)),
            (at(640.0, 719.0), at(0.0, 7.0)),
            (at(0.0, 300.0), at(-7.0, 0.0)),
            (at(1279.0, 300.0), at(7.0, 0.0)),
        ] {
            let mut l = placed(p);
            let raw = |raw| Frame { raw, ..frame(&[]) };
            assert_eq!(l.step(&raw(push)), push, "{p}");
            assert_eq!(l.step(&raw(-push)), Vec2::ZERO, "{p}: back in");
            for _ in 0..200 {
                assert_eq!(l.step(&raw(Vec2::ZERO)), Vec2::ZERO, "{p}: parked");
            }
            // A remote desktop's places for ways: bounded.
            assert!(l.step(&raw(push * 1e4)).length() <= RAW_MAX_PX);
            let unfocused = Frame {
                focused: false,
                ..raw(push)
            };
            assert_eq!(l.step(&unfocused), Vec2::ZERO);
        }
        // Not at an edge the raw motion alone does nothing.
        let mut l = placed(at(640.0, 360.0));
        let raw = Frame {
            raw: at(0.0, -7.0),
            ..frame(&[])
        };
        assert_eq!(l.step(&raw), Vec2::ZERO);
    }

    /// In a browser the pointer resting at the very edge turns gently,
    /// at most half a turn, and stops when it leaves or the focus goes.
    #[test]
    fn a_pointer_resting_at_a_browsers_edge_turns_gently() {
        let rest = Frame {
            browser: true,
            ..frame(&[])
        };
        let mut l = placed(at(640.0, 0.5));
        assert_eq!(l.step(&rest), Vec2::ZERO, "not at once");
        let run = |l: &mut PointerLook, f: &Frame, s: f32| {
            (0..(s / f.dt) as usize).map(|_| l.step(f)).sum::<Vec2>()
        };
        let up = run(&mut l, &rest, 1.25);
        assert_eq!(up.x, 0.0);
        assert!((up.y + EDGE_TURN_PX_S).abs() < 10.0, "{up}");
        let unfocused = Frame {
            focused: false,
            ..rest.clone()
        };
        assert_eq!(run(&mut l, &unfocused, 2.0), Vec2::ZERO);
        let gone = Frame {
            left: true,
            over: false,
            ..rest.clone()
        };
        l.step(&rest);
        l.step(&gone);
        assert_eq!(run(&mut l, &rest, 2.0), Vec2::ZERO);
        // Parked in a corner: half a turn, then rest.
        let mut l = placed(at(1279.5, 0.0));
        let all = run(&mut l, &rest, 30.0);
        assert!((all.x - EDGE_TURN_MAX_PX).abs() < 5.0, "{all}");
        assert_eq!(run(&mut l, &rest, 5.0), Vec2::ZERO);
        // Off the edge and back: again.
        l.step(&frame(&[at(1200.0, 300.0)]));
        l.step(&frame(&[at(1279.5, 300.0)]));
        assert!(run(&mut l, &rest, 2.0).x > 100.0);
    }

    #[test]
    fn a_drag_goes_on_outside_the_window() {
        let mut l = placed(at(10.0, 10.0));
        let held = |moves: &[Vec2]| Frame {
            held: true,
            ..frame(moves)
        };
        assert_eq!(l.step(&held(&[at(4.0, 10.0)])), at(-6.0, 0.0));
        let out = Frame {
            left: true,
            over: false,
            ..held(&[at(-30.0, 10.0)])
        };
        assert_eq!(l.step(&out), at(-34.0, 0.0));
        let past = Frame {
            over: false,
            ..held(&[at(-90.0, 10.0)])
        };
        assert_eq!(l.step(&past), at(-60.0, 0.0));
        // Let go outside: in again without a jump.
        assert_eq!(
            l.step(&Frame {
                over: false,
                ..frame(&[])
            }),
            Vec2::ZERO
        );
        assert_eq!(l.step(&frame(&[at(500.0, 400.0)])), Vec2::ZERO);
    }
}
