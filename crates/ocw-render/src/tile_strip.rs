//! The workshop's swipeable row of item tiles (spec 14 Phase 4, 4G
//! *Tiles*, *A row that swipes*): when a picker's tiles do not fit the
//! panel's rows (an upright phone: one row), they lie in one horizontal
//! row that a finger swipes, the mouse drags and the wheel or a trackpad
//! scrolls. Pure – no Bevy: the gesture → offset, the tap / swipe
//! threshold, the momentum, the snap to whole tiles and the clamp. The
//! glue (`workshop_strip`) feeds it the pointer and writes the offset
//! into the row's scroll position.
//!
//! Units are the caller's (the glue uses the row's physical pixels);
//! times are seconds.

/// A finger or the mouse that moves at most this far (logical px) from
/// where it pressed is a tap (it chooses the tile); farther, a swipe
/// (it scrolls and never chooses).
pub const TAP_SLOP_PX: f32 = 10.0;
/// The momentum: the row coasts on for this long at the release's speed
/// before it snaps to the nearest whole tile.
pub const MOMENTUM_S: f32 = 0.25;
/// How fast the row eases to its snap target (1/s; 1 − e^(−rate·dt) of
/// the way per frame).
pub const SNAP_RATE: f32 = 14.0;
/// A finger held still this long before it lifts gives no momentum.
pub const STILL_S: f64 = 0.1;
/// Beyond either end the row follows the finger at this share (a rubber
/// band; it springs back on release).
pub const OVERSCROLL: f32 = 0.35;
/// Wheel steps: one line of a mouse wheel scrolls this far (logical px).
pub const WHEEL_LINE_PX: f32 = 40.0;

/// The row's geometry: the width shown, the tiles' pitch (a tile and the
/// gap after it), a tile's width and the number of tiles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Strip {
    pub viewport: f32,
    pub pitch: f32,
    pub tile: f32,
    pub count: usize,
}

impl Strip {
    /// The width of all tiles with the gaps between them.
    pub fn content(&self) -> f32 {
        if self.count == 0 {
            return 0.0;
        }
        (self.count - 1) as f32 * self.pitch + self.tile
    }

    /// The farthest offset: the last tile at the right edge.
    pub fn max_offset(&self) -> f32 {
        (self.content() - self.viewport).max(0.0)
    }

    /// The tiles do not all fit: the row scrolls.
    pub fn scrolls(&self) -> bool {
        self.max_offset() > 0.5
    }

    pub fn clamp(&self, offset: f32) -> f32 {
        offset.clamp(0.0, self.max_offset())
    }

    /// The nearest stop to `offset`: a whole tile at the left edge, or the
    /// end (the last tile at the right edge).
    pub fn snap(&self, offset: f32) -> f32 {
        let max = self.max_offset();
        if self.pitch <= 0.0 || max <= 0.0 {
            return 0.0;
        }
        let tile_stop = ((offset / self.pitch).round() * self.pitch).min(max);
        if (max - offset).abs() < (tile_stop - offset).abs() {
            max
        } else {
            self.clamp(tile_stop)
        }
    }

    /// The offset nearest to `offset` that shows tile `i` whole.
    pub fn reveal(&self, offset: f32, i: usize) -> f32 {
        let left = i.min(self.count.saturating_sub(1)) as f32 * self.pitch;
        let right = left + self.tile;
        let o = if left < offset {
            left
        } else if right > offset + self.viewport {
            right - self.viewport
        } else {
            offset
        };
        self.clamp(o)
    }

    /// The share of tile `i` that is in view at `offset` (0 … 1).
    pub fn visible(&self, offset: f32, i: usize) -> f32 {
        if self.tile <= 0.0 {
            return 0.0;
        }
        let left = i as f32 * self.pitch - offset;
        let right = left + self.tile;
        ((right.min(self.viewport) - left.max(0.0)) / self.tile).clamp(0.0, 1.0)
    }
}

/// A press that is held: where it started, the row's offset then and the
/// last move (for the release's speed).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Drag {
    start: f32,
    start_offset: f32,
    last: f32,
    last_t: f64,
    /// Offset units per second, smoothed.
    velocity: f32,
    swiping: bool,
}

/// The row's scroll state.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TileScroll {
    /// The offset shown (0: the first tile at the left edge).
    pub offset: f32,
    /// Where the row eases to (a snap, the end of a wheel, a revealed tile).
    target: Option<f32>,
    drag: Option<Drag>,
    /// The last gesture was a swipe (until the next press): its release
    /// must not choose a tile.
    swiped: bool,
}

impl TileScroll {
    /// A finger or the mouse button went down over the row at `x`.
    pub fn press(&mut self, x: f32, t: f64) {
        self.target = None;
        self.swiped = false;
        self.drag = Some(Drag {
            start: x,
            start_offset: self.offset,
            last: x,
            last_t: t,
            velocity: 0.0,
            swiping: false,
        });
    }

    /// The held finger or mouse moved to `x`; a swipe once it is more than
    /// `slop` from where it pressed. The row follows it 1 : 1 (a rubber
    /// band beyond the ends).
    pub fn drag(&mut self, x: f32, t: f64, strip: &Strip, slop: f32) {
        let Some(d) = self.drag.as_mut() else {
            return;
        };
        if !d.swiping && (x - d.start).abs() > slop {
            d.swiping = true;
            self.swiped = true;
        }
        // A frame without a move (the mouse held still) keeps the time of
        // the last move: a press held still lifts without momentum.
        if x == d.last {
            return;
        }
        let dt = (t - d.last_t) as f32;
        if dt > 1e-4 {
            let v = -(x - d.last) / dt;
            d.velocity = if d.velocity == 0.0 {
                v
            } else {
                0.6 * v + 0.4 * d.velocity
            };
        }
        d.last = x;
        d.last_t = t;
        if d.swiping {
            let raw = d.start_offset - (x - d.start);
            let max = strip.max_offset();
            self.offset = if raw < 0.0 {
                raw * OVERSCROLL
            } else if raw > max {
                max + (raw - max) * OVERSCROLL
            } else {
                raw
            };
        }
    }

    /// The finger lifted or the button came up: a swipe coasts on with
    /// its speed and snaps to a whole tile; a tap leaves the row.
    pub fn release(&mut self, t: f64, strip: &Strip) {
        let Some(d) = self.drag.take() else {
            return;
        };
        if !d.swiping {
            return;
        }
        let v = if t - d.last_t > STILL_S {
            0.0
        } else {
            d.velocity
        };
        self.target = Some(strip.snap(self.offset + v * MOMENTUM_S));
    }

    /// The press ended without a release (the picker closed, the finger
    /// left the window): back to a stop, no tap.
    pub fn cancel(&mut self, strip: &Strip) {
        if self.drag.take().is_some_and(|d| d.swiping) {
            self.target = Some(strip.snap(self.offset));
        }
    }

    /// The wheel or a trackpad scrolled by `d` (positive: on to the later
    /// tiles); the row moves at once, clamped (no snap: a trackpad's
    /// small steps stay where they are).
    pub fn wheel(&mut self, d: f32, strip: &Strip) {
        if self.drag.is_some() {
            return;
        }
        let from = self.target.unwrap_or(self.offset);
        self.offset = strip.clamp(from + d);
        self.target = None;
    }

    /// Tile `i` got the focus (the keys, the pad): the row eases until it
    /// shows it whole.
    pub fn reveal(&mut self, i: usize, strip: &Strip) {
        if self.drag.is_some() {
            return;
        }
        let to = strip.reveal(self.target.unwrap_or(self.offset), i);
        if (to - self.offset).abs() > 0.5 {
            self.target = Some(to);
        }
    }

    /// Shows tile `i` whole at once (a new picker opened at its focus).
    pub fn jump_to(&mut self, i: usize, strip: &Strip) {
        self.drag = None;
        self.target = None;
        self.swiped = false;
        self.offset = strip.reveal(0.0, i);
    }

    /// One frame: the ease to the target, and a row left beyond its ends
    /// (a smaller window, fewer tiles) back inside.
    pub fn tick(&mut self, dt: f32, strip: &Strip) {
        if self.drag.is_some() {
            return;
        }
        if self.target.is_none() && (strip.clamp(self.offset) - self.offset).abs() > 0.5 {
            self.target = Some(strip.clamp(self.offset));
        }
        if let Some(to) = self.target {
            let to = strip.clamp(to);
            let k = 1.0 - (-SNAP_RATE * dt.max(0.0)).exp();
            self.offset += (to - self.offset) * k;
            if (to - self.offset).abs() < 0.5 {
                self.offset = to;
                self.target = None;
            }
        } else {
            self.offset = strip.clamp(self.offset);
        }
    }

    /// A finger or the mouse button is down on the row.
    pub fn pressed(&self) -> bool {
        self.drag.is_some()
    }

    /// The gesture under way, or the last one, is a swipe: its release
    /// chooses no tile.
    pub fn swiped(&self) -> bool {
        self.swiped
    }

    /// The row is still moving (an ease or a drag).
    pub fn moving(&self) -> bool {
        self.target.is_some() || self.drag.is_some_and(|d| d.swiping)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Six tiles of 100 in a row of 290 (pitch 110): max 360.
    fn strip() -> Strip {
        Strip {
            viewport: 290.0,
            pitch: 110.0,
            tile: 100.0,
            count: 6,
        }
    }

    fn settle(s: &mut TileScroll, strip: &Strip) {
        for _ in 0..200 {
            s.tick(1.0 / 60.0, strip);
        }
    }

    #[test]
    fn geometry_clamp_and_fit() {
        let st = strip();
        assert_eq!(st.content(), 650.0);
        assert_eq!(st.max_offset(), 360.0);
        assert!(st.scrolls());
        assert_eq!(st.clamp(-5.0), 0.0);
        assert_eq!(st.clamp(999.0), 360.0);
        let three = Strip { count: 2, ..st };
        assert!(!three.scrolls(), "two tiles fit");
        assert_eq!(three.max_offset(), 0.0);
        let none = Strip { count: 0, ..st };
        assert_eq!(none.content(), 0.0);
        assert_eq!(none.snap(50.0), 0.0);
    }

    #[test]
    fn snap_goes_to_whole_tiles_or_the_end() {
        let st = strip();
        assert_eq!(st.snap(40.0), 0.0);
        assert_eq!(st.snap(60.0), 110.0);
        assert_eq!(st.snap(230.0), 220.0);
        // Near the end: the last tile at the right edge.
        assert_eq!(st.snap(340.0), 330.0);
        assert_eq!(st.snap(350.0), 360.0);
        assert_eq!(st.snap(-80.0), 0.0);
        assert_eq!(st.snap(800.0), 360.0);
    }

    #[test]
    fn reveal_shows_a_tile_whole_with_the_least_move() {
        let st = strip();
        assert_eq!(st.reveal(0.0, 1), 0.0, "already whole");
        assert_eq!(st.reveal(0.0, 3), 3.0 * 110.0 + 100.0 - 290.0);
        assert_eq!(st.reveal(300.0, 1), 110.0);
        assert_eq!(st.reveal(0.0, 99), 360.0, "past the end: the last");
        assert!((st.visible(0.0, 0) - 1.0).abs() < 1e-6);
        // The fourth tile is cut off at the edge: there is more.
        let cut = st.visible(0.0, 2);
        assert!(cut > 0.5 && cut < 1.0, "{cut}");
        assert_eq!(st.visible(0.0, 5), 0.0);
    }

    #[test]
    fn a_small_move_is_a_tap_and_does_not_scroll() {
        let st = strip();
        let mut s = TileScroll::default();
        s.press(200.0, 0.0);
        s.drag(206.0, 0.05, &st, TAP_SLOP_PX);
        assert!(!s.swiped());
        assert_eq!(s.offset, 0.0);
        s.release(0.1, &st);
        assert!(!s.swiped(), "a tap chooses");
        settle(&mut s, &st);
        assert_eq!(s.offset, 0.0);
    }

    #[test]
    fn a_swipe_follows_the_finger_then_snaps_and_never_taps() {
        let st = strip();
        let mut s = TileScroll::default();
        s.press(250.0, 0.0);
        assert!(s.pressed());
        // Slowly 150 to the left, held still before lifting: no momentum.
        for k in 1..=15 {
            s.drag(250.0 - 10.0 * k as f32, k as f64 * 0.02, &st, TAP_SLOP_PX);
        }
        assert!(s.swiped());
        assert!((s.offset - 150.0).abs() < 1e-3, "1 : 1 with the finger");
        s.release(1.0, &st);
        assert!(s.swiped(), "the release of a swipe chooses nothing");
        assert!(!s.pressed());
        settle(&mut s, &st);
        assert_eq!(s.offset, 110.0, "snapped to the second tile");
        // The next press forgets the swipe.
        s.press(10.0, 2.0);
        assert!(!s.swiped());
    }

    #[test]
    fn a_flick_coasts_on_with_momentum() {
        let st = strip();
        let mut s = TileScroll::default();
        s.press(250.0, 0.0);
        // 60 px in 0.06 s: 1000 px/s, lifted at once.
        for k in 1..=3 {
            s.drag(250.0 - 20.0 * k as f32, k as f64 * 0.02, &st, TAP_SLOP_PX);
        }
        s.release(0.07, &st);
        settle(&mut s, &st);
        // 60 + 1000 × 0.25 = 310 → the fourth tile at the left edge.
        assert_eq!(s.offset, 330.0);
        // A flick the other way back to the start.
        s.press(50.0, 1.0);
        for k in 1..=3 {
            s.drag(
                50.0 + 30.0 * k as f32,
                1.0 + k as f64 * 0.02,
                &st,
                TAP_SLOP_PX,
            );
        }
        s.release(1.07, &st);
        settle(&mut s, &st);
        assert_eq!(s.offset, 0.0);
    }

    #[test]
    fn beyond_the_ends_a_rubber_band_that_springs_back() {
        let st = strip();
        let mut s = TileScroll::default();
        s.press(100.0, 0.0);
        s.drag(200.0, 0.5, &st, TAP_SLOP_PX);
        assert!(s.offset < 0.0 && s.offset > -100.0, "{}", s.offset);
        s.release(1.0, &st);
        settle(&mut s, &st);
        assert_eq!(s.offset, 0.0);
    }

    #[test]
    fn the_wheel_scrolls_clamped_and_reveal_eases_to_a_tile() {
        let st = strip();
        let mut s = TileScroll::default();
        s.wheel(-30.0, &st);
        assert_eq!(s.offset, 0.0);
        s.wheel(120.0, &st);
        assert_eq!(s.offset, 120.0);
        s.wheel(1000.0, &st);
        assert_eq!(s.offset, 360.0);
        s.reveal(0, &st);
        assert!(s.moving());
        settle(&mut s, &st);
        assert_eq!(s.offset, 0.0);
        s.reveal(5, &st);
        settle(&mut s, &st);
        assert_eq!(s.offset, 360.0);
        s.jump_to(2, &st);
        assert_eq!(s.offset, 2.0 * 110.0 + 100.0 - 290.0);
    }

    #[test]
    fn a_cancelled_swipe_snaps_and_a_shrunk_row_clamps() {
        let st = strip();
        let mut s = TileScroll::default();
        s.press(250.0, 0.0);
        s.drag(170.0, 0.5, &st, TAP_SLOP_PX);
        s.cancel(&st);
        settle(&mut s, &st);
        assert_eq!(s.offset, 110.0);
        // Fewer tiles (another picker): back inside.
        let short = Strip { count: 3, ..st };
        settle(&mut s, &short);
        assert_eq!(s.offset, short.max_offset());
    }
}
