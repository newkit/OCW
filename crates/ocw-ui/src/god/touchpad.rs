//! Looking around with a touchpad (spec §14 Phase 13B *Touchpad*), pure:
//! two-finger scrolling turns the view like the mouse, pinching (or Ctrl +
//! two fingers) scales the speed like the wheel, and a mouse wheel keeps
//! scaling the speed.
//!
//! What tells a touchpad from a wheel ([`TouchpadSense`]):
//!
//! - **Wayland, macOS:** winit reports a wheel's whole notches as lines and
//!   a touchpad as pixels (macOS: also a Magic Mouse, whose surface scrolls
//!   the same way). A high-resolution wheel on Wayland may send the parts
//!   of a notch as pixels too (winit 0.30 takes no `value120` events):
//!   those parts look, its whole notches stay the wheel;
//!   `controls.touchpad_look off` for it.
//! - **X11, Windows:** both come as lines; a notch is a whole line, a
//!   touchpad's steps are fractions. A wheel with a high resolution mode
//!   looks the same: `controls.touchpad_look off` for it.
//! - **Browsers:** both come as pixels; the page's own `WheelEvent` tells
//!   them apart ([`browser_note`]), and a pinch is a wheel event with
//!   `ctrlKey` set that no key was pressed for. On a Mac an ordinary mouse
//!   is the hard case: its accelerated wheel sends any size of step, some
//!   of them just as a touchpad does – `off` for it.
//!
//! **Direction:** the fingers move the view as the mouse does (right turns
//! right, up looks up) with *natural scrolling* on, the usual setting of
//! touchpads. The system reports the scrolling already turned round when
//! it is off, so `controls.touchpad_reverse` turns it back.

use ocw_sim::god::SCALE_STEP;

/// `controls.touchpad_look`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum TouchpadLook {
    /// Two fingers on what looks like a touchpad turn the view.
    #[default]
    Auto,
    /// Every scrolling turns the view, a wheel's too.
    On,
    /// Every scrolling is the wheel (the speed).
    Off,
}

impl TouchpadLook {
    pub const CHOICES: [&'static str; 3] = ["auto", "on", "off"];

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "on" => Some(Self::On),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

/// What the browser says about its latest wheel event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WheelNote {
    /// From a touchpad (no wheel notches).
    pub touchpad: bool,
    /// `ctrlKey`: a pinch (browsers send it as Ctrl + wheel), or Ctrl held.
    pub pinch: bool,
}

/// Reads a browser's `WheelEvent`: `delta` (`deltaX`, `deltaY`),
/// `wheel_delta` (`wheelDeltaX`, `wheelDeltaY`), `pixels` (`deltaMode` 0)
/// and `ctrlKey`. A wheel's notch is 120 `wheelDelta` units whatever it
/// scrolls; a touchpad's are its pixels × −3 or any other number (exactly
/// 120 only by chance, within a swipe, which [`TouchpadSense`] goes on).
/// Chrome on a Mac scales a mouse's step by its acceleration: tenths of a
/// notch in 1/65536 – 4.000244 px for one –, which no finger sends.
pub fn browser_note(delta: [f64; 2], wheel_delta: [f64; 2], pixels: bool, ctrl: bool) -> WheelNote {
    let notched = |i: usize| {
        let w = wheel_delta[i];
        let tenths = (delta[i] / 4.0).round();
        let off = (delta[i] - 4.0 * tenths).abs();
        let mac_step = tenths != 0.0 && off > 1e-5 && off < 4e-4;
        (w != 0.0 && w % 120.0 == 0.0) || mac_step
    };
    WheelNote {
        touchpad: pixels && !notched(0) && !notched(1),
        pinch: ctrl,
    }
}

/// One scroll event as winit reports it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scroll {
    /// Lines (else physical pixels).
    pub lines: bool,
    /// Positive: the content moves right / down (natural scrolling: the
    /// fingers move right / down).
    pub x: f32,
    pub y: f32,
}

/// What a scroll event is read with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollContext {
    pub now_s: f64,
    /// Physical pixels per logical one.
    pub scale: f32,
    /// A Ctrl key is held.
    pub ctrl: bool,
    /// The browser's word on it.
    pub note: Option<WheelNote>,
    pub look: TouchpadLook,
    /// Turn the other way (natural scrolling off).
    pub reverse: bool,
}

/// What a scroll event does.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct ScrollRead {
    /// The view's turn, in pixels of mouse movement (right, down).
    pub look_px: (f32, f32),
    /// Wheel steps of the speed scale.
    pub steps: f64,
}

/// Pixels of a wheel step where the wheel comes as pixels.
pub const PX_PER_STEP: f32 = 40.0;
/// Pixels of finger movement in one line, where a touchpad comes as lines:
/// X11's libinput driver scrolls a line every 15 px; Windows' 120 units a
/// line are about 40 px.
pub const PX_PER_LINE: f32 = if cfg!(target_os = "linux") {
    15.0
} else {
    40.0
};
/// A whole-line step this soon after a touchpad's belongs to the same
/// swipe (s).
pub const SWIPE_S: f64 = 0.3;
/// A browser's pinch: the zoom factor is e^(pixels / 100).
const PINCH_PX: f64 = 100.0;

/// The speed steps of a pinch by the factor `zoom` (2: twice as fast).
fn zoom_steps(zoom: f64) -> f64 {
    zoom.ln() / SCALE_STEP.ln()
}

/// The speed steps of a pinch gesture event (macOS: the change of the
/// magnification, 0.1 = 10 % larger).
pub fn pinch_steps(magnify: f32) -> f64 {
    zoom_steps((1.0 + f64::from(magnify)).max(0.1))
}

/// Tells a touchpad's scrolling from a wheel's, event by event.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct TouchpadSense {
    /// When a touchpad scrolled last (s), and whether in lines.
    last: Option<(f64, bool)>,
}

impl TouchpadSense {
    fn is_touchpad(&mut self, e: &Scroll, c: &ScrollContext) -> bool {
        let fraction = |v: f32| (v - v.round()).abs() > 0.004;
        let sure = match c.note {
            Some(n) => n.touchpad,
            None => !e.lines || fraction(e.x) || fraction(e.y),
        };
        // (A line after pixels is a wheel's whole notch: a touchpad keeps
        // to one unit.)
        let swiping = self
            .last
            .is_some_and(|(t, lines)| lines == e.lines && (0.0..SWIPE_S).contains(&(c.now_s - t)));
        if sure {
            self.last = Some((c.now_s, e.lines));
        }
        sure || swiping
    }

    /// Reads one scroll event.
    pub fn read(&mut self, e: &Scroll, c: &ScrollContext) -> ScrollRead {
        let touchpad = self.is_touchpad(e, c);
        let scale = c.scale.max(0.1);
        let looks = match c.look {
            TouchpadLook::Auto => touchpad,
            TouchpadLook::On => true,
            TouchpadLook::Off => false,
        };
        let pinch = c.note.is_some_and(|n| n.pinch);
        if pinch && touchpad && !e.lines {
            return ScrollRead {
                steps: zoom_steps((f64::from(e.y / scale) / PINCH_PX).exp()),
                ..Default::default()
            };
        }
        if !looks || pinch || c.ctrl {
            return ScrollRead {
                steps: f64::from(if e.lines { e.y } else { e.y / PX_PER_STEP }),
                ..Default::default()
            };
        }
        let k =
            if e.lines { PX_PER_LINE } else { 1.0 / scale } * if c.reverse { -1.0 } else { 1.0 };
        ScrollRead {
            look_px: (e.x * k, e.y * k),
            steps: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: ScrollContext = ScrollContext {
        now_s: 10.0,
        scale: 1.0,
        ctrl: false,
        note: None,
        look: TouchpadLook::Auto,
        reverse: false,
    };

    fn px(x: f32, y: f32) -> Scroll {
        Scroll { lines: false, x, y }
    }

    fn lines(x: f32, y: f32) -> Scroll {
        Scroll { lines: true, x, y }
    }

    fn read(e: Scroll, c: ScrollContext) -> ScrollRead {
        TouchpadSense::default().read(&e, &c)
    }

    #[test]
    fn pixels_look_and_whole_lines_are_the_wheel() {
        assert_eq!(read(px(12.0, -7.5), C).look_px, (12.0, -7.5));
        assert_eq!(read(px(12.0, -7.5), C).steps, 0.0);
        // Logical pixels on a scaled screen.
        assert_eq!(
            read(px(12.0, -8.0), ScrollContext { scale: 2.0, ..C }).look_px,
            (6.0, -4.0)
        );
        for y in [1.0, -1.0, 3.0] {
            let r = read(lines(0.0, y), C);
            assert_eq!((r.look_px, r.steps), ((0.0, 0.0), f64::from(y)));
        }
        // A tilting wheel's sideways notch is not a touchpad.
        assert_eq!(read(lines(1.0, 0.0), C), ScrollRead::default());
        let reversed = ScrollContext { reverse: true, ..C };
        assert_eq!(read(px(12.0, -7.5), reversed).look_px, (-12.0, 7.5));
    }

    /// X11 and Windows: a touchpad comes as fractions of lines; a whole
    /// line within its swipe still looks, a notch after it does not.
    #[test]
    fn fractions_of_lines_are_a_touchpad() {
        let mut s = TouchpadSense::default();
        let r = s.read(&lines(0.0, 0.2), &C);
        assert!((r.look_px.1 - 0.2 * PX_PER_LINE).abs() < 1e-4 && r.steps == 0.0);
        let soon = ScrollContext { now_s: 10.1, ..C };
        assert_eq!(s.read(&lines(0.0, 1.0), &soon).look_px.1, PX_PER_LINE);
        // A high-resolution wheel on Wayland: the parts of a notch come as
        // pixels, the whole notch as a line, which stays the wheel.
        let mut w = TouchpadSense::default();
        assert_eq!(w.read(&px(0.0, 7.5), &C).look_px.1, 7.5);
        assert_eq!(w.read(&lines(0.0, 1.0), &soon).steps, 1.0);
        let later = ScrollContext { now_s: 10.6, ..C };
        assert_eq!(s.read(&lines(0.0, 1.0), &later).steps, 1.0);
    }

    #[test]
    fn the_setting_decides_a_misjudged_device() {
        let on = ScrollContext {
            look: TouchpadLook::On,
            ..C
        };
        let r = read(lines(0.0, 1.0), on);
        assert_eq!((r.look_px.1, r.steps), (PX_PER_LINE, 0.0));
        let off = ScrollContext {
            look: TouchpadLook::Off,
            ..C
        };
        let r = read(px(5.0, 20.0), off);
        assert_eq!((r.look_px, r.steps), ((0.0, 0.0), 0.5));
        for c in TouchpadLook::CHOICES {
            assert_eq!(TouchpadLook::parse(c).unwrap().name(), c);
        }
        assert_eq!(TouchpadLook::parse("maybe"), None);
    }

    /// Pinching and Ctrl + two fingers scale the speed: nothing the wheel
    /// did is lost on a touchpad.
    #[test]
    fn pinch_and_ctrl_scale_the_speed() {
        let ctrl = ScrollContext { ctrl: true, ..C };
        let r = read(px(3.0, 40.0), ctrl);
        assert_eq!((r.look_px, r.steps), ((0.0, 0.0), 1.0));
        let f = |steps: f64| SCALE_STEP.powf(steps);
        assert!((f(pinch_steps(1.0)) - 2.0).abs() < 1e-9, "spread to twice");
        assert!(pinch_steps(-0.5) < 0.0 && pinch_steps(-3.0).is_finite());
        // A browser's pinch.
        let note = |touchpad| ScrollContext {
            note: Some(WheelNote {
                touchpad,
                pinch: true,
            }),
            ..C
        };
        let r = read(px(0.0, 10.0), note(true));
        assert!((f(r.steps) - 0.1f64.exp()).abs() < 1e-6 && r.look_px == (0.0, 0.0));
        // Ctrl + a real wheel is the wheel, as before.
        assert_eq!(read(px(0.0, 120.0), note(false)).steps, 3.0);
    }

    /// A swipe that happens to send 40 px in one event goes on looking.
    #[test]
    fn a_browsers_swipe_goes_on_over_a_notchs_number() {
        let mut s = TouchpadSense::default();
        let at = |now_s, d: f64| ScrollContext {
            now_s,
            note: Some(browser_note([0.0, d], [0.0, -3.0 * d], true, false)),
            ..C
        };
        assert_eq!(s.read(&px(0.0, -7.0), &at(10.0, 7.0)).look_px.1, -7.0);
        assert_eq!(s.read(&px(0.0, -40.0), &at(10.1, 40.0)).look_px.1, -40.0);
        assert_eq!(s.read(&px(0.0, -40.0), &at(11.0, 40.0)).steps, -1.0);
    }

    /// The numbers browsers send (Chrome on Windows / Linux / a Mac,
    /// Firefox). The Mac's are from Chromium's sources, not measured.
    #[test]
    fn a_browsers_wheel_event_says_what_it_comes_from() {
        let touchpad = |d: [f64; 2], w: [f64; 2]| browser_note(d, w, true, false).touchpad;
        assert!(!touchpad([0.0, 100.0], [0.0, -120.0]), "Chrome, a notch");
        assert!(!touchpad([0.0, 120.0], [0.0, -120.0]), "Chrome on Linux");
        assert!(!touchpad([0.0, 102.0], [0.0, -240.0]), "two notches");
        assert!(!touchpad([100.0, 0.0], [-120.0, 0.0]), "Shift + wheel");
        assert!(!browser_note([0.0, 3.0], [0.0, -120.0], false, false).touchpad);
        assert!(touchpad([0.0, 4.0], [0.0, -12.0]));
        assert!(!touchpad([0.0, 40.0], [0.0, -120.0]), "Chrome on a Mac");
        for (d, w) in [(4.000244140625, -12.0), (-12.0001220703125, 36.0)] {
            assert!(!touchpad([0.0, d], [0.0, w]), "… accelerated: {d}");
        }
        assert!(touchpad([0.0, 4.5], [0.0, -13.0]));
        assert!(touchpad([0.0, 12.0], [0.0, -36.0]));
        assert!(touchpad([-1.5, 7.25], [4.0, -21.0]));
        assert!(touchpad([0.0, 6.7], [0.0, -8.0]), "Windows' small steps");
        assert!(browser_note([0.0, -2.0], [0.0, 6.0], true, true).pinch);
    }
}
