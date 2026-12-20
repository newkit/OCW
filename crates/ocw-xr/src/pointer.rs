//! The laser pointer of the VR menu (spec 14 Phase 14, 14I *Sticks
//! everywhere*, stage 2 of the decision of 2026-12-20): a ray from a
//! controller's aim pose onto the menu's panel, the trigger as the click.
//!
//! Pure maths, shared by the desktop's OpenXR mode and WebXR:
//!
//! - [`hit_panel`]: the ray against the panel's quad → the panel's UV
//!   (0 … 1, from the top left) and the point;
//! - [`PanelLayout::target`]: a point on the panel (px of the menu's
//!   picture) → the row or tile, a value row's ‹ / › arrow, the globe;
//! - [`LaserPointer`]: one frame's hit and trigger → hover, click, the
//!   value steps of a drag along a value row, the globe's grab;
//! - [`ActiveHand`]: which controller holds the ray (the right one, or the
//!   one whose trigger was pulled last).
//!
//! The menu's panel floats ahead of the rider's eye point
//! ([`menu_panel_pose`]): the same place in both apps.

use glam::{Quat, Vec3};

use crate::Pose;

/// The panel's place ahead of and below the rider's eye point (m).
pub const MENU_PANEL_AHEAD_M: f32 = 1.1;
pub const MENU_PANEL_BELOW_M: f32 = 0.12;
/// The panel's width (m; its height follows the UI's 16 : 9).
pub const MENU_PANEL_WIDTH_M: f32 = 1.2;
/// The UI's picture on the panel (px).
pub const MENU_PANEL_PX: [u32; 2] = [1280, 720];

/// The panel's size (m).
pub fn menu_panel_size_m() -> [f32; 2] {
    let [w, h] = MENU_PANEL_PX;
    [MENU_PANEL_WIDTH_M, MENU_PANEL_WIDTH_M * h as f32 / w as f32]
}

/// The panel's centre and orientation in the world for the rider's eye
/// point `eyes` and the bike's heading `yaw` (radians about +Y; 0: ahead
/// is −Z). The panel's +Z (its front) faces the eyes.
pub fn menu_panel_pose(eyes: Vec3, yaw: f32) -> Pose {
    let q = Quat::from_rotation_y(yaw);
    let ahead = q * Vec3::NEG_Z;
    Pose::new(
        q,
        eyes + ahead * MENU_PANEL_AHEAD_M - Vec3::Y * MENU_PANEL_BELOW_M,
    )
}

/// The heading (about +Y) of a pose's −Z, for [`menu_panel_pose`].
pub fn yaw_of(q: Quat) -> f32 {
    let f = q * Vec3::NEG_Z;
    (-f.x).atan2(-f.z)
}

/// The longest ray (m): beyond it the pointer hits nothing.
pub const RAY_MAX_M: f32 = 8.0;

/// A ray in the world: where it starts and where it points (unit).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub dir: Vec3,
}

impl Ray {
    /// The ray of an aim pose (OpenXR's `aim`, WebXR's `targetRaySpace`):
    /// from its position along its −Z.
    pub fn from_pose(p: &Pose) -> Self {
        Self {
            origin: p.position,
            dir: (p.orientation * Vec3::NEG_Z).normalize_or_zero(),
        }
    }

    /// From `origin` towards `to`.
    pub fn towards(origin: Vec3, to: Vec3) -> Self {
        Self {
            origin,
            dir: (to - origin).normalize_or_zero(),
        }
    }

    pub fn at(&self, t: f32) -> Vec3 {
        self.origin + self.dir * t
    }

    pub fn is_valid(&self) -> bool {
        self.origin.is_finite() && self.dir.is_finite() && (self.dir.length() - 1.0).abs() < 1e-3
    }
}

/// Where a ray meets the panel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelHit {
    /// 0 … 1 each, from the panel's top left corner.
    pub uv: [f32; 2],
    /// The point in the world.
    pub point: Vec3,
    /// Along the ray (m).
    pub distance: f32,
}

/// The ray against the panel (centre and orientation `panel`, its front
/// +Z, `size_m` wide and high): only from the front, inside the quad and
/// within [`RAY_MAX_M`].
pub fn hit_panel(ray: &Ray, panel: &Pose, size_m: [f32; 2]) -> Option<PanelHit> {
    if !ray.is_valid() {
        return None;
    }
    let normal = panel.orientation * Vec3::Z;
    let facing = ray.dir.dot(normal);
    // Parallel, or from behind (the panel's back is not a menu).
    if facing > -1e-4 {
        return None;
    }
    let t = (panel.position - ray.origin).dot(normal) / facing;
    if !(0.0..=RAY_MAX_M).contains(&t) {
        return None;
    }
    let point = ray.at(t);
    let local = panel.orientation.inverse() * (point - panel.position);
    let [w, h] = size_m;
    let u = local.x / w + 0.5;
    let v = 0.5 - local.y / h;
    ((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v)).then_some(PanelHit {
        uv: [u, v],
        point,
        distance: t,
    })
}

/// A box on the panel's picture: left, top, width, height (px).
pub type Rect = [f32; 4];

fn inside(r: &Rect, p: [f32; 2]) -> bool {
    p[0] >= r[0] && p[1] >= r[1] && p[0] < r[0] + r[2] && p[1] < r[1] + r[3]
}

/// What the menu shows where (px of the panel's picture): each item's row
/// or tile by its index, the value rows' ‹ / › arrows, the globe's picture.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PanelLayout {
    pub px: [f32; 2],
    pub rows: Vec<Option<Rect>>,
    pub arrows: Vec<(usize, i8, Rect)>,
    pub globe: Option<Rect>,
}

/// What the dot is on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    /// Item `i`'s row or tile.
    Row(usize),
    /// Value row `i`'s ‹ (−1) or › (+1) arrow.
    Arrow(usize, i8),
    /// The globe, at this share of its picture (0 … 1 from its top left).
    Globe([f32; 2]),
    /// The panel, nothing to choose there.
    Panel,
}

impl PanelLayout {
    /// The panel's UV as a point on its picture.
    pub fn to_px(&self, uv: [f32; 2]) -> [f32; 2] {
        [uv[0] * self.px[0], uv[1] * self.px[1]]
    }

    /// The globe's share at `p` (not clamped: a grab dragged off it).
    pub fn globe_at(&self, p: [f32; 2]) -> Option<[f32; 2]> {
        let g = self.globe?;
        (g[2] > 0.0 && g[3] > 0.0).then(|| [(p[0] - g[0]) / g[2], (p[1] - g[1]) / g[3]])
    }

    /// What is at `p`: the globe (drawn over the menu), an arrow, a row.
    pub fn target(&self, p: [f32; 2]) -> Target {
        if let Some(g) = &self.globe
            && inside(g, p)
            && let Some(at) = self.globe_at(p)
        {
            return Target::Globe(at);
        }
        if let Some((i, d, _)) = self.arrows.iter().find(|(_, _, r)| inside(r, p)) {
            return Target::Arrow(*i, *d);
        }
        self.rows
            .iter()
            .position(|r| r.is_some_and(|r| inside(&r, p)))
            .map_or(Target::Panel, Target::Row)
    }
}

/// The trigger counts as pulled beyond this …
pub const TRIGGER_ON: f32 = 0.6;
/// … and as let go below this (no chatter at the edge).
pub const TRIGGER_OFF: f32 = 0.35;
/// A drag along a value row steps its value once per this many px of the
/// panel's picture (1280 px wide: a step per 2.5 cm on the panel).
pub const DRAG_STEP_PX: f32 = 28.0;

/// One thing the pointer did to the menu this frame (the app turns them
/// into its pointer events: `ocw_render::menu::MenuPointerEvent`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerEvent {
    /// The dot moved onto item `i`: the focus follows (the highlight).
    Aim(usize),
    /// Item `i` was clicked (pulled and let go on it, not dragged).
    Click(usize),
    /// Value row `i` one step left (−1) or right (+1): its arrow pulled,
    /// or a drag along the row.
    Step(usize, i8),
}

/// The globe under the pointer: where (its share, 0 … 1 from its top
/// left; beyond while a grab is dragged off it) and whether the trigger
/// holds it (a grab turns it, a short pull picks there).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GlobeGrab {
    pub at: [f32; 2],
    pub down: bool,
}

/// What a pull started on.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Press {
    Row { i: usize, x0: f32, steps: i32 },
    Arrow,
    Globe,
    Nothing,
}

/// One frame of the pointer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PointerFrame {
    pub events: Vec<PointerEvent>,
    /// The globe under the dot or held (`None`: neither).
    pub globe: Option<GlobeGrab>,
    /// What the dot is on (`None`: the ray misses the panel).
    pub target: Option<Target>,
    /// The trigger is pulled (the dot drawn pressed).
    pub down: bool,
}

/// The pointer's state between frames: the trigger with its hysteresis,
/// what a pull started on, the row under the dot.
#[derive(Debug, Clone, Default)]
pub struct LaserPointer {
    down: bool,
    press: Option<Press>,
    aimed: Option<usize>,
    globe_last: [f32; 2],
}

impl LaserPointer {
    /// Back to rest (the menu closed, the panel gone).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// One frame: `at` the dot on the panel's picture (`None`: the ray
    /// misses it), `trigger` the pointing hand's trigger (0 … 1),
    /// `is_value(i)` whether item `i` is a value row ("Label:  < v >": a
    /// drag along it steps the value).
    pub fn update(
        &mut self,
        layout: &PanelLayout,
        at: Option<[f32; 2]>,
        trigger: f32,
        is_value: impl Fn(usize) -> bool,
    ) -> PointerFrame {
        let mut out = PointerFrame::default();
        let was = self.down;
        self.down = if was {
            trigger > TRIGGER_OFF
        } else {
            trigger > TRIGGER_ON
        };
        let target = at.map(|p| layout.target(p));
        out.target = target;
        out.down = self.down;
        // Pulled now: what is under the dot.
        if self.down && !was {
            self.press = Some(match (target, at) {
                (Some(Target::Row(i)), Some(p)) => Press::Row {
                    i,
                    x0: p[0],
                    steps: 0,
                },
                (Some(Target::Arrow(i, d)), _) => {
                    out.events.push(PointerEvent::Step(i, d));
                    Press::Arrow
                }
                (Some(Target::Globe(g)), _) => {
                    self.globe_last = g;
                    Press::Globe
                }
                _ => Press::Nothing,
            });
        }
        match self.press {
            // Held on a value row: a drag along it steps the value.
            Some(Press::Row { i, x0, steps }) if self.down => {
                if is_value(i)
                    && let Some(p) = at
                {
                    let now = ((p[0] - x0) / DRAG_STEP_PX).trunc() as i32;
                    let d: i8 = if now > steps { 1 } else { -1 };
                    for _ in 0..(now - steps).abs() {
                        out.events.push(PointerEvent::Step(i, d));
                    }
                    self.press = Some(Press::Row { i, x0, steps: now });
                }
            }
            // Let go on the row it was pulled on, not dragged: a click.
            Some(Press::Row { i, steps, .. }) if !self.down => {
                if steps == 0 && target == Some(Target::Row(i)) {
                    out.events.push(PointerEvent::Click(i));
                }
                self.press = None;
            }
            Some(Press::Globe) => {
                if let Some(g) = at.and_then(|p| layout.globe_at(p)) {
                    self.globe_last = g;
                }
                out.globe = Some(GlobeGrab {
                    at: self.globe_last,
                    down: self.down,
                });
                if !self.down {
                    self.press = None;
                }
            }
            Some(_) if !self.down => self.press = None,
            _ => {}
        }
        // Not held: the globe under the dot (its zoom, the hint).
        if out.globe.is_none()
            && self.press.is_none()
            && let Some(Target::Globe(g)) = target
        {
            out.globe = Some(GlobeGrab { at: g, down: false });
        }
        // The dot on a row (or its arrow) the focus follows – not while a
        // pull holds something (a drag along a value row keeps its row).
        let on = match target {
            Some(Target::Row(i) | Target::Arrow(i, _)) => Some(i),
            _ => None,
        };
        if self.press.is_none() || matches!(self.press, Some(Press::Nothing)) {
            if let Some(i) = on
                && self.aimed != Some(i)
            {
                out.events.push(PointerEvent::Aim(i));
            }
            self.aimed = on;
        }
        out
    }
}

/// A controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Hand {
    Left,
    #[default]
    Right,
}

impl Hand {
    pub fn index(self) -> usize {
        match self {
            Hand::Left => 0,
            Hand::Right => 1,
        }
    }

    pub fn other(self) -> Self {
        match self {
            Hand::Left => Hand::Right,
            Hand::Right => Hand::Left,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Hand::Left => "left",
            Hand::Right => "right",
        }
    }
}

/// Which controller holds the ray: the right one by default; the one
/// whose trigger was pulled last takes it ("last trigger pulled"), if it
/// has an aim pose. A hand without one hands the ray to the other.
#[derive(Debug, Clone, Default)]
pub struct ActiveHand {
    pub hand: Hand,
    was: [bool; 2],
}

impl ActiveHand {
    /// This frame's hand from the triggers (left, right) and which hands
    /// have an aim pose; `None`: neither has one.
    pub fn update(&mut self, triggers: [f32; 2], aims: [bool; 2]) -> Option<Hand> {
        for (k, hand) in [Hand::Left, Hand::Right].into_iter().enumerate() {
            let pulled = triggers[k] > TRIGGER_ON;
            if pulled && !self.was[k] && aims[k] {
                self.hand = hand;
            }
            self.was[k] = if self.was[k] {
                triggers[k] > TRIGGER_OFF
            } else {
                pulled
            };
        }
        if aims[self.hand.index()] {
            Some(self.hand)
        } else if aims[self.hand.other().index()] {
            Some(self.hand.other())
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel() -> (Pose, [f32; 2]) {
        // 1 m ahead of the origin, facing it.
        (Pose::from_position(Vec3::new(0.0, 1.5, -1.0)), [1.2, 0.675])
    }

    #[test]
    fn a_ray_hits_the_panel_at_its_uv() {
        let (p, size) = panel();
        let centre = Ray::towards(Vec3::new(0.0, 1.5, 0.0), p.position);
        let h = hit_panel(&centre, &p, size).expect("hits");
        assert!((h.uv[0] - 0.5).abs() < 1e-4 && (h.uv[1] - 0.5).abs() < 1e-4);
        assert!((h.distance - 1.0).abs() < 1e-4);
        // The top left corner area: u, v small.
        let tl = Ray::towards(Vec3::new(0.0, 1.5, 0.0), Vec3::new(-0.5, 1.8, -1.0));
        let h = hit_panel(&tl, &p, size).expect("hits");
        assert!((h.uv[0] - (0.5 - 0.5 / 1.2)).abs() < 1e-3, "{h:?}");
        assert!((h.uv[1] - (0.5 - 0.3 / 0.675)).abs() < 1e-3, "{h:?}");
        // Beside it, away from it, from behind: nothing.
        let beside = Ray::towards(Vec3::new(0.0, 1.5, 0.0), Vec3::new(2.0, 1.5, -1.0));
        assert_eq!(hit_panel(&beside, &p, size), None);
        let away = Ray::towards(Vec3::new(0.0, 1.5, 0.0), Vec3::new(0.0, 1.5, 1.0));
        assert_eq!(hit_panel(&away, &p, size), None);
        let behind = Ray::towards(Vec3::new(0.0, 1.5, -2.0), p.position);
        assert_eq!(hit_panel(&behind, &p, size), None);
        // Too far.
        let far = Ray::towards(Vec3::new(0.0, 1.5, 20.0), p.position);
        assert_eq!(hit_panel(&far, &p, size), None);
    }

    #[test]
    fn a_turned_panel_is_hit_in_its_own_frame() {
        let eyes = Vec3::new(5.0, 1.6, 3.0);
        let yaw = std::f32::consts::FRAC_PI_2;
        let p = menu_panel_pose(eyes, yaw);
        // Turned a quarter left: ahead is −X.
        assert!(
            (p.position.x - (5.0 - MENU_PANEL_AHEAD_M)).abs() < 1e-4,
            "{p:?}"
        );
        assert!((p.position.y - (1.6 - MENU_PANEL_BELOW_M)).abs() < 1e-4);
        assert!((yaw_of(p.orientation) - yaw).abs() < 1e-4);
        let size = menu_panel_size_m();
        // A point right of the centre (the panel's +X is world −Z here).
        let to = p.transform_point(Vec3::new(0.3, 0.0, 0.0));
        let h = hit_panel(&Ray::towards(eyes, to), &p, size).expect("hits");
        assert!((h.uv[0] - (0.5 + 0.3 / size[0])).abs() < 1e-3, "{h:?}");
        assert!((h.uv[1] - 0.5).abs() < 1e-3);
        // The aim pose's −Z is the ray.
        let aim = Pose::new(Quat::from_rotation_y(yaw), eyes);
        let r = Ray::from_pose(&aim);
        assert!((r.dir - Vec3::NEG_X).length() < 1e-4);
    }

    fn layout() -> PanelLayout {
        PanelLayout {
            px: [1280.0, 720.0],
            rows: vec![
                Some([700.0, 100.0, 500.0, 40.0]),
                Some([700.0, 150.0, 500.0, 40.0]),
                None,
                Some([700.0, 250.0, 500.0, 40.0]),
            ],
            arrows: vec![
                (3, -1, [1050.0, 250.0, 40.0, 40.0]),
                (3, 1, [1160.0, 250.0, 40.0, 40.0]),
            ],
            globe: Some([0.0, 0.0, 640.0, 720.0]),
        }
    }

    #[test]
    fn the_layout_names_what_is_under_the_dot() {
        let l = layout();
        assert_eq!(l.target([800.0, 120.0]), Target::Row(0));
        assert_eq!(l.target([800.0, 170.0]), Target::Row(1));
        assert_eq!(l.target([1070.0, 260.0]), Target::Arrow(3, -1));
        assert_eq!(l.target([1170.0, 260.0]), Target::Arrow(3, 1));
        assert_eq!(l.target([900.0, 260.0]), Target::Row(3));
        assert_eq!(l.target([320.0, 360.0]), Target::Globe([0.5, 0.5]));
        assert_eq!(l.target([800.0, 600.0]), Target::Panel);
        assert_eq!(l.to_px([0.5, 0.25]), [640.0, 180.0]);
    }

    fn value(i: usize) -> bool {
        i == 3
    }

    #[test]
    fn the_dot_aims_and_a_pull_on_a_row_clicks_it() {
        let l = layout();
        let mut p = LaserPointer::default();
        let f = p.update(&l, Some([800.0, 120.0]), 0.0, value);
        assert_eq!(f.events, [PointerEvent::Aim(0)]);
        // Resting there: nothing new.
        assert!(
            p.update(&l, Some([810.0, 121.0]), 0.0, value)
                .events
                .is_empty()
        );
        let f = p.update(&l, Some([800.0, 170.0]), 0.0, value);
        assert_eq!(f.events, [PointerEvent::Aim(1)]);
        // Pulled and let go on row 1: a click (once).
        assert!(
            p.update(&l, Some([800.0, 170.0]), 1.0, value)
                .events
                .is_empty()
        );
        assert!(
            p.update(&l, Some([801.0, 171.0]), 0.5, value)
                .events
                .is_empty()
        );
        let f = p.update(&l, Some([801.0, 171.0]), 0.1, value);
        assert_eq!(f.events, [PointerEvent::Click(1)]);
        assert!(
            p.update(&l, Some([801.0, 171.0]), 0.0, value)
                .events
                .is_empty()
        );
        // Pulled on row 1, let go on row 0: no click.
        p.update(&l, Some([800.0, 170.0]), 1.0, value);
        let f = p.update(&l, Some([800.0, 120.0]), 0.0, value);
        assert!(!f.events.contains(&PointerEvent::Click(0)));
        assert!(!f.events.contains(&PointerEvent::Click(1)));
        // Off the panel: no click, no aim.
        p.update(&l, Some([800.0, 170.0]), 1.0, value);
        assert!(p.update(&l, None, 0.0, value).events.is_empty());
    }

    #[test]
    fn a_drag_along_a_value_row_steps_it_and_does_not_click() {
        let l = layout();
        let mut p = LaserPointer::default();
        p.update(&l, Some([800.0, 260.0]), 0.0, value);
        p.update(&l, Some([800.0, 260.0]), 1.0, value);
        let f = p.update(&l, Some([800.0 + 2.5 * DRAG_STEP_PX, 262.0]), 1.0, value);
        assert_eq!(
            f.events,
            [PointerEvent::Step(3, 1), PointerEvent::Step(3, 1)]
        );
        let f = p.update(&l, Some([800.0 - 1.2 * DRAG_STEP_PX, 262.0]), 1.0, value);
        assert_eq!(f.events, [PointerEvent::Step(3, -1); 3]);
        let f = p.update(&l, Some([800.0 - 1.2 * DRAG_STEP_PX, 262.0]), 0.0, value);
        assert!(
            f.events
                .iter()
                .all(|e| !matches!(e, PointerEvent::Click(_))),
            "{f:?}"
        );
        // A plain row does not step when dragged.
        p.update(&l, Some([800.0, 120.0]), 0.0, value);
        p.update(&l, Some([800.0, 120.0]), 1.0, value);
        let f = p.update(&l, Some([900.0, 120.0]), 1.0, value);
        assert!(f.events.is_empty(), "{f:?}");
        // Its arrow pulled: one step at once.
        p.update(&l, Some([900.0, 120.0]), 0.0, value);
        let f = p.update(&l, Some([1170.0, 260.0]), 1.0, value);
        assert!(f.events.contains(&PointerEvent::Step(3, 1)), "{f:?}");
    }

    #[test]
    fn the_globe_is_grabbed_dragged_and_let_go() {
        let l = layout();
        let mut p = LaserPointer::default();
        // Pointing at it: the globe knows where (no grab).
        let f = p.update(&l, Some([320.0, 360.0]), 0.0, value);
        assert_eq!(
            f.globe,
            Some(GlobeGrab {
                at: [0.5, 0.5],
                down: false
            })
        );
        let f = p.update(&l, Some([320.0, 360.0]), 1.0, value);
        assert_eq!(f.globe.map(|g| g.down), Some(true));
        // Dragged off the globe onto the list: still held, where it is.
        let f = p.update(&l, Some([800.0, 120.0]), 1.0, value);
        let g = f.globe.expect("held");
        assert!(g.down && g.at[0] > 1.0, "{g:?}");
        assert!(f.events.is_empty(), "no aim at the list while held: {f:?}");
        // Off the panel: the last place.
        let f = p.update(&l, None, 1.0, value);
        assert_eq!(f.globe, Some(g));
        // Let go: one frame up, then nothing (not over the globe).
        let f = p.update(&l, None, 0.0, value);
        assert_eq!(f.globe.map(|g| g.down), Some(false));
        assert_eq!(p.update(&l, None, 0.0, value).globe, None);
    }

    #[test]
    fn the_last_trigger_pulled_takes_the_ray() {
        let mut h = ActiveHand::default();
        assert_eq!(h.update([0.0, 0.0], [true, true]), Some(Hand::Right));
        // The left trigger pulled: the left hand points.
        assert_eq!(h.update([0.9, 0.0], [true, true]), Some(Hand::Left));
        assert_eq!(h.update([0.5, 0.0], [true, true]), Some(Hand::Left));
        assert_eq!(h.update([0.0, 0.0], [true, true]), Some(Hand::Left));
        // The right one pulled: back.
        assert_eq!(h.update([0.0, 0.9], [true, true]), Some(Hand::Right));
        // A hand without its pose hands the ray over; none: no ray.
        assert_eq!(h.update([0.0, 0.0], [true, false]), Some(Hand::Left));
        assert_eq!(h.update([0.0, 0.0], [false, false]), None);
        // A pull without a pose does not take it.
        let mut h = ActiveHand::default();
        assert_eq!(h.update([0.9, 0.0], [false, true]), Some(Hand::Right));
    }
}
