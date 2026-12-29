//! The workshop scene's camera (spec §14 Phase 4, 4A *Camera states*):
//! a pure state machine. Every change of state is an eased move of
//! [`MOVE_S`] from wherever the camera is (no cuts); the stand view
//! orbits and zooms within the limits of §3.2.2 (0.8–4 m, pitch −10° …
//! 70°) with a short inertia after a flick.

use bevy::math::{Mat4, Quat, Vec2, Vec3};
use ocw_assets::workshop::Layout;

/// Length of a camera move between two states (s).
pub const MOVE_S: f32 = 0.6;
/// A station reached by a tap, a number key or the pad flies a little
/// longer (s; the user, 2026-12-01: "clicking then on something makes the
/// camera fly there").
pub const FLY_S: f32 = 0.75;
/// The fly-in through the room's open side when the workshop opens (s).
pub const FLY_IN_S: f32 = 1.2;
/// A move between the start room's wall and the workshop turns round (s).
pub const TURN_S: f32 = 1.1;
/// The camera flight when the app opens in the start room (spec 3.2.8; s).
pub const START_FLIGHT_S: f32 = 4.0;
/// The start room's list at the left edge, its margins included: this much
/// of the window's height wide (vh; `ocw_render::menu`'s room list).
pub const ROOM_LIST_VH: f32 = ocw_render::menu::ROOM_LIST_WIDTH_VH + 2.0 * 2.0;
/// Vertical field of view (rad); the renderer uses the same.
pub const FOV_Y: f32 = 0.75;
/// Orbit distance limits around the stand bike (m).
pub const MIN_DIST: f32 = 0.8;
pub const MAX_DIST: f32 = 4.0;
/// Orbit pitch limits (rad): −10° … 70°.
pub const MIN_PITCH: f32 = -10.0 * std::f32::consts::PI / 180.0;
pub const MAX_PITCH: f32 = 70.0 * std::f32::consts::PI / 180.0;
/// A flick keeps turning for this long (s).
pub const INERTIA_S: f32 = 0.3;
/// The part close-up: the camera this far from the part (m).
pub const PART_DIST: f32 = 1.1;
/// The face close-up's vertical field of view (rad; spec §14 Phase 4,
/// 4N: the head fills much of the picture).
pub const FACE_FOV_Y: f32 = 0.5;
/// … and where the head sits across the picture (normalised x: left of
/// the middle, beside the picker on the right).
pub const FACE_SCREEN_X: f32 = -0.3;

/// Where the camera is and what it looks at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub eye: Vec3,
    pub target: Vec3,
    /// Vertical field of view (rad).
    pub fov: f32,
}

impl Pose {
    /// A pose with the room's field of view ([`FOV_Y`]).
    pub fn new(eye: Vec3, target: Vec3) -> Pose {
        Pose {
            eye,
            target,
            fov: FOV_Y,
        }
    }

    pub fn lerp(self, o: Pose, t: f32) -> Pose {
        Pose {
            eye: self.eye.lerp(o.eye, t),
            target: self.target.lerp(o.target, t),
            fov: self.fov + (o.fov - self.fov) * t,
        }
    }

    /// Heading, pitch and distance of what the pose looks at (heading 0 is
    /// −Z, a quarter turn +X).
    fn heading(&self) -> (f32, f32, f32) {
        let d = self.target - self.eye;
        let flat = Vec2::new(d.x, d.z).length();
        (d.x.atan2(-d.z), d.y.atan2(flat), d.length())
    }

    /// Between two poses that look different ways: the eye straight, the
    /// view turned the shorter way about the vertical.
    pub fn turn_to(self, o: Pose, t: f32) -> Pose {
        use std::f32::consts::{PI, TAU};
        let ((y0, p0, d0), (y1, p1, d1)) = (self.heading(), o.heading());
        let turn = (y1 - y0 + PI).rem_euclid(TAU) - PI;
        let (yaw, pitch) = (y0 + turn * t, p0 + (p1 - p0) * t);
        let dir = Vec3::new(
            yaw.sin() * pitch.cos(),
            pitch.sin(),
            -yaw.cos() * pitch.cos(),
        );
        let eye = self.eye.lerp(o.eye, t);
        Pose {
            eye,
            target: eye + dir * (d0 + (d1 - d0) * t),
            fov: self.fov + (o.fov - self.fov) * t,
        }
    }

    /// The view-projection matrix for a window of `aspect` (width / height).
    // glam's older names: the same matrices as the new free functions.
    #[allow(deprecated)]
    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        Mat4::perspective_rh(self.fov, aspect.max(0.1), 0.05, 100.0)
            * Mat4::look_at_rh(self.eye, self.target, Vec3::Y)
    }

    /// `p` in normalised device coordinates (x right, y up, −1 … 1), or
    /// `None` behind the camera.
    pub fn project(&self, aspect: f32, p: Vec3) -> Option<Vec2> {
        let c = self.view_proj(aspect) * p.extend(1.0);
        (c.w > 1e-4).then(|| Vec2::new(c.x / c.w, c.y / c.w))
    }

    /// `p` in window pixels (origin top left) for a window of `size`.
    pub fn to_screen(self, size: Vec2, p: Vec3) -> Option<Vec2> {
        let n = self.project(size.x / size.y.max(1.0), p)?;
        Some(Vec2::new(
            (n.x + 1.0) * 0.5 * size.x,
            (1.0 - n.y) * 0.5 * size.y,
        ))
    }
}

/// Smooth start and stop (smoothstep).
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The orbit around the stand bike: yaw (0 = from the front of the room,
/// +Z), pitch (up) and distance, with inertia.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Orbit {
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
    /// Turn rate after a flick (rad/s: yaw, pitch) and its time left.
    spin: Vec2,
    spin_left: f32,
}

impl Default for Orbit {
    fn default() -> Self {
        Self {
            yaw: 0.13,
            pitch: 0.18,
            dist: 1.9,
            spin: Vec2::ZERO,
            spin_left: 0.0,
        }
    }
}

impl Orbit {
    /// Turns by `delta` (rad: yaw, pitch); `dt` > 0 makes it a flick
    /// that keeps turning for [`INERTIA_S`].
    pub fn turn(&mut self, delta: Vec2, dt: f32) {
        self.yaw += delta.x;
        self.pitch = (self.pitch + delta.y).clamp(MIN_PITCH, MAX_PITCH);
        if dt > 0.0 && delta != Vec2::ZERO {
            self.spin = delta / dt;
            self.spin_left = INERTIA_S;
        }
    }

    /// Zooms by `steps` (positive = closer), within the limits.
    pub fn zoom(&mut self, steps: f32) {
        self.dist = (self.dist * 0.88f32.powf(steps)).clamp(MIN_DIST, MAX_DIST);
    }

    /// The inertia's share of this frame.
    pub fn update(&mut self, dt: f32) {
        if self.spin_left <= 0.0 {
            return;
        }
        let k = self.spin_left / INERTIA_S;
        let step = self.spin * dt.min(self.spin_left) * k;
        self.yaw += step.x;
        self.pitch = (self.pitch + step.y).clamp(MIN_PITCH, MAX_PITCH);
        self.spin_left -= dt;
    }

    #[cfg(test)]
    pub fn spinning(&self) -> bool {
        self.spin_left > 0.0
    }

    /// The eye around `centre`.
    pub fn eye(&self, centre: Vec3) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        centre + Vec3::new(sy * cp, sp, cy * cp) * self.dist
    }
}

/// The camera states (spec §14 Phase 4, 4A).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum View {
    /// On entering: stand and wall in view.
    Overview,
    /// Panned along the wall to hook `i`.
    Wall(usize),
    /// Close to the bike on the stand, orbiting.
    Stand,
    /// Flown to a part at `anchor` (world), framed at the left third.
    Part(Vec3),
    /// The workbench with the parts shelf (4D).
    Bench,
    /// The changing corner (4C).
    Mirror,
    /// The character editor (W4): over the rider's shoulder into the
    /// mirror; `front`: straight at the rider (no reflection, low quality);
    /// `face`: the head in a close-up (a face, hair, facial-hair, glasses
    /// or helmet picker is open, spec §14 Phase 4, 4N), from between the
    /// rider and the mirror.
    ///
    /// `part`: a body region's close-up (an index into
    /// `picker::Region::ALL`: the torso, the hands, the legs, the feet)
    /// while its picker is open – the selected part framed, the picker
    /// beside it (the user, 2026-12-01: "and when selected, have the
    /// camera fly there").
    Dress {
        front: bool,
        face: bool,
        part: Option<usize>,
    },
    /// Beside the open panel (4T): the bike, a part of it, the rider or a
    /// part of theirs in the middle of what the panel leaves free.
    Page(Shot),
    /// *Try on the bike*: the rider on the stand bike, from the side.
    TryOn,
    /// The photo wall (spec 14 Phase 4, 4P W-P5): square on to the front
    /// wall's pin board.
    PhotoWall,
    /// One photo of the wall large: close in front of its centre.
    Photo(Vec3),
    /// The start room with its list (spec 3.2.8): the wall opposite the
    /// bikes, its three places beside the list on the left.
    Home,
    /// The same wall with *Open rooms* (stage 5): its board large, right of
    /// the page's panels.
    Rooms,
    /// ... with *Planned rides* (stage 7): its calendar.
    Planned,
}

/// What [`View::Page`] shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shot {
    Bike,
    /// A part of the stand's bike (world).
    Part(Vec3),
    Body,
    Torso,
    Hands,
    Legs,
    Feet,
    Head,
    /// The head from further to the side: a ponytail hides behind it.
    Hair,
}

impl Shot {
    /// Of the rider, who then stands turned to the camera.
    pub fn of_the_rider(self) -> bool {
        !matches!(self, Shot::Bike | Shot::Part(_))
    }

    /// How the rider stands for it (rad about the vertical), from the way
    /// they face at the mirror.
    pub fn yaw(self) -> f32 {
        let to = PAGE_FROM;
        (-to.z).atan2(to.x) + if self == Shot::Hair { 0.7 } else { 0.2 }
    }
}

/// From where the rider is seen beside the panel: from the room's front,
/// the wall of bikes behind them.
const PAGE_FROM: Vec3 = Vec3::new(-0.42, 0.0, 0.91);

/// Where a camera at `eye` looks so that `subject` is at `at` of its picture
/// (−1 … 1, right and up); `tan`: of half its field of view.
pub fn aimed(eye: Vec3, subject: Vec3, at: Vec2, tan: f32, aspect: f32) -> Vec3 {
    let mut target = subject;
    for _ in 0..12 {
        let ahead = (target - eye).normalize();
        let side = ahead.cross(Vec3::Y).normalize();
        let up = side.cross(ahead);
        let v = subject - eye;
        let d = v.dot(ahead);
        let seen = Vec2::new(v.dot(side) / (d * tan * aspect), v.dot(up) / (d * tan));
        let off = (seen - at) * tan * d;
        target = eye + ahead * d + side * (off.x * aspect) + up * off.y;
    }
    target
}

impl View {
    /// Whether the camera looks at the start room's wall: the menu has the
    /// input, nothing of the workshop does.
    pub fn at_wall(self) -> bool {
        matches!(self, View::Home | View::Rooms | View::Planned)
    }
}

/// The whole rider's view over the shoulder: the eye this much further
/// from what it looks at than the layout's view (the feet on the window).
pub const DRESS_UPRIGHT_BACK: f32 = 1.3;
/// The front view's (no reflection) field of view on an upright window
/// (rad, vertical).
pub const DRESS_UPRIGHT_FRONT_FOV: f32 = 1.45;

/// The share of the window's width the panels of the start room's pages take
/// (two side by side in a wide window, [`ocw_render::menu_beside`]).
pub fn panels_share(aspect: f32) -> f32 {
    let panels = if ocw_render::menu_beside::fits(aspect) {
        2.0 * ROOM_LIST_VH
    } else {
        ROOM_LIST_VH
    };
    (panels / (100.0 * aspect.max(1.2))).min(0.74)
}

/// The fixed poses of the room's views.
pub struct Poses<'a> {
    pub layout: &'a Layout,
    /// The rider's height against the default (the head's height).
    pub scale: f32,
    /// The rider at the mirror turned about the vertical (rad,
    /// `Dress::yaw`): a body part's close-up frames the part where it is
    /// now, not where it was before the turn (spec 4C).
    pub yaw: f32,
    /// The window's shape (width / height): a close-up puts what it shows
    /// beside the picker – left of the panel on a wide window, above it
    /// on an upright phone (the panel from 52 % of the height down).
    pub aspect: f32,
    /// How near [`View::Page`] is (< 1 closer).
    pub zoom: f32,
}

/// A close-up: the eye at `eye`, `item` placed beside the picker (left
/// third on a window of `a` = width / height ≥ 1, the upper quarter on an
/// upright one).
pub fn frame_beside_panel(eye: Vec3, item: Vec3, fov: f32, a: f32) -> Pose {
    let d = eye.distance(item).max(0.05);
    let half_h = (fov * 0.5).tan() * d;
    let fwd = (item - eye).normalize_or(Vec3::NEG_Z);
    let right = fwd.cross(Vec3::Y).normalize_or(Vec3::X);
    let up = right.cross(fwd).normalize_or(Vec3::Y);
    let target = if a < 1.0 {
        // Upright: the item at 26 % from the top (the panel below).
        item - up * 0.48 * half_h
    } else {
        // Wide: the item at the left third (the panel on the right).
        item + right * 0.35 * half_h * a
    };
    Pose { eye, target, fov }
}

impl Poses<'_> {
    /// The middle of the bike on the stand (the orbit's centre).
    pub fn stand_centre(&self) -> Vec3 {
        self.layout.stand_bike.0 + Vec3::Y * 0.55
    }

    pub fn pose(&self, view: View, orbit: &Orbit) -> Pose {
        let l = self.layout;
        let stand = self.stand_centre();
        let from = |v: ocw_assets::workshop::View| Pose::new(v.eye, v.target);
        match view {
            View::Overview => from(l.overview_view()),
            View::Wall(i) => {
                // Further back than the layout's view: the whole hung bike and
                // its card (above the hint bar) in the picture.
                let v = l.wall_view(i.min(l.hooks.len().saturating_sub(1)));
                Pose::new(
                    Vec3::new(v.eye.x, 1.45, v.eye.z + 1.6),
                    Vec3::new(v.target.x, 1.35, v.target.z),
                )
            }
            View::Stand => Pose::new(orbit.eye(stand), stand),
            View::Part(anchor) => {
                // From the orbit's direction, close, the part beside the
                // picker (left third; upright: above the panel).
                let dir = (orbit.eye(stand) - stand).normalize_or(Vec3::Z);
                let eye = anchor + dir * PART_DIST;
                frame_beside_panel(eye, anchor, FOV_Y, self.aspect)
            }
            View::Bench => from(l.bench_view()),
            View::Mirror => from(l.mirror_view()),
            View::Dress {
                front, face: true, ..
            } => self.face_close_up(front),
            View::Dress {
                front,
                part: Some(i),
                ..
            } => self.region_close_up(front, i),
            View::Dress { front, .. } => {
                let mut p = from(l.dress_view(front));
                if self.aspect < 1.0 && front {
                    // The front view stands between the rider and the
                    // glass: no room to step back, a wider lens instead.
                    p.fov = DRESS_UPRIGHT_FRONT_FOV;
                } else if !front {
                    // Further back, so the whole rider – the feet's marker
                    // too – is above the hint bar (the feet were below the
                    // window at 390 x 844 and at 1280 x 720).
                    p.eye = p.target + (p.eye - p.target) * DRESS_UPRIGHT_BACK;
                    p.target.y -= 0.12;
                }
                p
            }
            View::Page(shot) => self.beside_panel(shot, orbit),
            View::TryOn => from(l.try_on_view()),
            View::PhotoWall => {
                // The whole board across the window (upright: further back).
                let (c, size) = ocw_assets::workshop::decor::photo_wall_area(l);
                let half_w = (FOV_Y * 0.5).tan() * self.aspect.max(0.1);
                let d = (size.x * 0.58 / half_w).clamp(3.0, 7.5);
                Pose::new(Vec3::new(c.x, 1.7, c.z - d), Vec3::new(c.x, 1.72, c.z))
            }
            View::Photo(p) => Pose::new(p - Vec3::Z * 0.75, p),
            View::Home => self.home(),
            View::Rooms => self.beside_page(ocw_render::room_board::PLACE),
            View::Planned => self.beside_page(ocw_render::wall_calendar::PLACE),
        }
    }

    /// [`View::Page`]: `shot` in the middle of the free area – right of the
    /// panel, or above it on an upright window.
    fn beside_panel(&self, shot: Shot, orbit: &Orbit) -> Pose {
        use ocw_render::workshop_page::{UPRIGHT_TOP, WIDE_RIGHT};
        let aspect = self.aspect.max(0.1);
        let stand = self.stand_centre();
        // The free area (shares of the window) and its middle.
        let (free, mid) = if aspect < 1.0 {
            (
                Vec2::new(1.0, UPRIGHT_TOP),
                Vec2::new(0.0, 1.0 - UPRIGHT_TOP),
            )
        } else {
            let panel = (WIDE_RIGHT / 720.0 / aspect).min(0.6);
            (Vec2::new(1.0 - panel, 1.0), Vec2::new(panel, 0.0))
        };
        // What is looked at, from where, and half of its width and height.
        let (subject, eye, half) = if shot.of_the_rider() {
            let head = ocw_render::thumbs::head_centre(self.scale, 0.0).y;
            let s = self.scale;
            let (y, half, far) = match shot {
                Shot::Head | Shot::Hair => (head - 0.03, 0.24, 1.5),
                Shot::Torso => (head - 0.33 * s, 0.52 * s, 2.6),
                Shot::Hands => (head - 0.78 * s, 0.42 * s, 2.4),
                Shot::Legs => (head * 0.45, 0.5 * s, 2.6),
                Shot::Feet => (0.22, 0.34, 2.2),
                // (A phone's low free area is at the lens's upper edge, which
                // draws things longer: a little more room over the head.)
                _ if free.y < 1.0 => (head * 0.6, head * 0.78, 3.0),
                _ => (head * 0.53, head * 0.68, 3.0),
            };
            let (feet, _) = self.layout.mirror_rider();
            // (A low free area from further back: the lens stays narrow,
            // and what is at its upper edge is not pulled out of it.)
            let far = far / free.y.sqrt();
            let eye = feet + PAGE_FROM * far + Vec3::Y * (y.max(0.5) + 0.08);
            (
                feet + Vec3::Y * y,
                eye,
                Vec2::new((half * 0.6).min(0.36), half),
            )
        } else {
            let dir = (orbit.eye(stand) - stand).normalize_or(Vec3::Z);
            match shot {
                Shot::Part(at) => (at, at + dir * 1.7, Vec2::new(0.42, 0.42)),
                _ => (stand, stand + dir * 2.6, Vec2::new(1.1, 0.62)),
            }
        };
        // The room ends behind a camera far back: framed from where it can
        // stand, or the head is over the upper edge on a phone.
        let eye = self.layout.keep_eye_inside(eye, subject);
        let d = eye.distance(subject);
        let half = half * self.zoom;
        let tan = (half.y / free.y).max(half.x / free.x / aspect) / d;
        Pose {
            eye,
            target: aimed(eye, subject, mid, tan, aspect),
            fov: 2.0 * tan.atan(),
        }
    }

    /// [`View::Home`]: the three places of the front wall fill what the list
    /// leaves of the window's width, at any shape from 4:3 to ultrawide.
    fn home(&self) -> Pose {
        let (x0, x1) = self.layout.wall_places_span();
        // An upright or square window: as 6:5 (its list is scaled down).
        let a = self.aspect.max(1.2);
        // The list's share of the width, and the wall's width in the picture
        // (0.2 m beside the places on both sides).
        let list = (ROOM_LIST_VH / (100.0 * a)).min(0.5);
        let wide = (x1 - x0 + 0.4) / (1.0 - list);
        // Narrow windows see more floor and ceiling: a step back for them.
        let d = 5.4 + ((16.0 / 9.0 - a) * 2.25).clamp(0.0, 1.0);
        // Looking at the front wall, −X is on the right.
        let x = (x0 + x1) * 0.5 + list * wide * 0.5;
        let z = ocw_assets::workshop::FRONT_Z;
        Pose {
            eye: Vec3::new(x, 1.75, z - d),
            target: Vec3::new(x, 1.85, z),
            fov: 2.0 * (wide / (2.0 * d * a)).atan(),
        }
    }

    /// [`View::Rooms`], [`View::Planned`]: the wall's thing at `place` fills
    /// what the panels leave ([`panels_share`]).
    fn beside_page(&self, place: usize) -> Pose {
        use ocw_assets::workshop::WALL_OBJECT;
        let at = self.layout.wall_places()[place];
        let a = self.aspect.max(1.2);
        let taken = panels_share(self.aspect);
        // The wall's width in the picture: the board and 0.1 m beside it, at
        // most two thirds of the window high.
        let wide = ((WALL_OBJECT.x + 0.2) / (1.0 - taken)).max(a * WALL_OBJECT.y / 0.66);
        let d = 3.2;
        let x = at.x + taken * wide * 0.5;
        Pose {
            eye: Vec3::new(x, 1.8, at.z - d),
            target: Vec3::new(x, 1.85, at.z),
            fov: 2.0 * (wide / (2.0 * d * a)).atan(),
        }
    }

    /// The flight at the app's start (spec 3.2.8) at `t` (0 … 1): from the
    /// front corner along the bikes, turning to the front wall; at rest at
    /// both ends, and at the end exactly at [`View::Home`].
    pub fn start_flight(&self, t: f32) -> Pose {
        let home = self.home();
        let t = t.clamp(0.0, 1.0);
        if t >= 1.0 {
            return home;
        }
        // Speed and acceleration start and end at zero.
        let s = t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
        let lo = self.layout.bounds.0.x;
        let p = [
            Vec3::new(lo + 1.6, 1.95, 2.5),
            Vec3::new(lo + 1.4, 1.8, -1.3),
            Vec3::new(home.eye.x - 1.6, 1.7, -1.5),
            home.eye,
        ];
        let u = 1.0 - s;
        let eye = p[0] * (u * u * u)
            + p[1] * (3.0 * u * u * s)
            + p[2] * (3.0 * u * s * s)
            + p[3] * (s * s * s);
        // The heading (0: at the bikes' wall, a quarter turn: along it, half
        // a turn: at the front wall) and the pitch.
        let (yaw0, pitch0) = (0.9_f32, -0.12_f32);
        let look = home.target - home.eye;
        let pitch1 = look.y.atan2(look.z);
        let yaw = yaw0 + (std::f32::consts::PI - yaw0) * s.powf(1.5);
        let pitch = pitch0 + (pitch1 - pitch0) * s;
        let dir = Vec3::new(
            yaw.sin() * pitch.cos(),
            pitch.sin(),
            -yaw.cos() * pitch.cos(),
        );
        Pose {
            eye,
            target: eye + dir * look.length(),
            fov: 0.95 + (home.fov - 0.95) * s,
        }
    }
}

impl Poses<'_> {
    /// The head of the rider standing at the mirror (world).
    pub fn head(&self) -> Vec3 {
        self.spots()[0]
    }

    /// The standing rider's body points (`Region` order: the buttons) turned with the
    /// rider by [`Self::yaw`] about the vertical through its feet.
    pub fn spots(&self) -> [Vec3; ocw_render::workshop::BODY_MARKERS] {
        let (feet, _) = self.layout.mirror_rider();
        let q = Quat::from_rotation_y(self.yaw);
        self.layout
            .rider_hotspots(self.scale)
            .map(|p| feet + q * (p - feet))
    }

    /// The face close-up (spec §14 Phase 4, 4N): between the rider and the
    /// mirror, 0.8 m in front of the face and a little to its right (the
    /// ears, the hair's side), the head left of the middle (the picker on
    /// the right). Straight at the face, not into the glass: the mirror's
    /// picture magnified that much would be blurred (with and without the
    /// reflection alike).
    fn face_close_up(&self, _front: bool) -> Pose {
        let head = self.head();
        // The rider faces +X (the mirror); +Z is its right.
        let eye = head + Vec3::new(0.72, 0.04, 0.32);
        let a = self.aspect;
        if a < 1.0 {
            // Upright: the face above the panel.
            return frame_beside_panel(eye, head, FACE_FOV_Y, a);
        }
        let d = eye.distance(head);
        let right = (head - eye).cross(Vec3::Y).normalize_or(Vec3::Z);
        let half_w = (FACE_FOV_Y * 0.5).tan() * a * d;
        Pose {
            eye,
            target: head - right * FACE_SCREEN_X * half_w,
            fov: FACE_FOV_Y,
        }
    }

    /// A body region's close-up (the torso, the hands, the legs, the
    /// feet): from the editor's direction, 1.5 m from the region's
    /// hotspot (the feet a little closer), beside the picker.
    fn region_close_up(&self, front: bool, i: usize) -> Pose {
        let spots = self.spots();
        let spot = spots[i.min(spots.len() - 1)];
        let whole = self.layout.dress_view(front);
        let dir = (whole.eye - whole.target).normalize_or(Vec3::X);
        let dist = if i + 1 >= spots.len() { 1.2 } else { 1.5 };
        frame_beside_panel(spot + dir * dist, spot, FOV_Y, self.aspect)
    }
}

/// The camera machine: the current view and the eased move to it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraMachine {
    pub view: View,
    from: Pose,
    t: f32,
    /// This move's length (s): [`MOVE_S`], [`FLY_S`] or [`FLY_IN_S`].
    dur: f32,
    /// The move is the fly-in (any input ends it).
    flying_in: bool,
    /// The fly-in is the flight at the app's start ([`Poses::start_flight`]).
    start_flight: bool,
    /// The move turns about the vertical instead of drawing the point looked
    /// at through the eye: to and from [`View::Home`], which looks the other
    /// way.
    turning: bool,
}

impl CameraMachine {
    /// Starts at `view` without a move.
    pub fn new(view: View, at: Pose) -> Self {
        Self {
            view,
            from: at,
            t: MOVE_S,
            dur: MOVE_S,
            flying_in: false,
            start_flight: false,
            turning: false,
        }
    }

    /// Moves to `view`, starting from `current` (the pose shown now).
    pub fn go(&mut self, view: View, current: Pose) {
        self.go_for(view, current, MOVE_S);
    }

    /// Moves to `view` in `dur` seconds (during the fly-in the rest of it:
    /// `?open=mirror` turns to the mirror on the way in).
    pub fn go_for(&mut self, view: View, current: Pose, dur: f32) {
        if view == self.view {
            return;
        }
        self.turning = view.at_wall() != self.view.at_wall();
        if self.flying_in && self.moving() && !self.turning {
            self.dur = (self.dur - self.t).max(dur);
        } else {
            self.dur = if self.turning { dur.max(TURN_S) } else { dur };
            self.flying_in = false;
        }
        self.start_flight = false;
        self.view = view;
        self.from = current;
        self.t = 0.0;
    }

    /// The fly-in: from `outside` to the current view in [`FLY_IN_S`].
    pub fn fly_in(&mut self, outside: Pose) {
        self.from = outside;
        self.t = 0.0;
        self.dur = FLY_IN_S;
        self.flying_in = true;
        self.start_flight = false;
        self.turning = false;
    }

    /// The flight at the app's start ([`Poses::start_flight`]) to the current
    /// view.
    pub fn start_flight(&mut self) {
        self.t = 0.0;
        self.dur = START_FLIGHT_S;
        self.flying_in = true;
        self.start_flight = true;
    }

    /// Whether [`Self::start_flight`] is under way.
    pub fn on_start_flight(&self) -> bool {
        self.start_flight && self.flying_in()
    }

    /// The fly-in under way.
    pub fn flying_in(&self) -> bool {
        self.flying_in && self.moving()
    }

    /// Ends the move at once (the fly-in skipped).
    pub fn finish(&mut self) {
        self.t = self.dur;
        self.flying_in = false;
        self.start_flight = false;
    }

    pub fn update(&mut self, dt: f32) {
        self.t = (self.t + dt.max(0.0)).min(self.dur);
    }

    /// Still moving between two states.
    pub fn moving(&self) -> bool {
        self.t < self.dur
    }

    /// How far the move is (0 … 1).
    pub fn progress(&self) -> f32 {
        (self.t / self.dur.max(1e-3)).clamp(0.0, 1.0)
    }

    /// The pose to show, with `goal` the current view's pose (the stand's
    /// moves with the orbit).
    pub fn pose(&self, goal: Pose) -> Pose {
        let t = ease(self.t / self.dur.max(1e-3));
        if self.turning && t < 1.0 {
            self.from.turn_to(goal, t)
        } else {
            self.from.lerp(goal, t)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        ocw_assets::workshop::layout(6)
    }

    /// Regression (the WebKit run at 390 x 844, 2026-12-02): on an upright
    /// phone the dressing room shows the whole rider – every body marker,
    /// the feet's too, on the window above the hint bar – turned or not.
    #[test]
    fn the_dressing_room_shows_every_marker_on_a_phone() {
        let l = layout();
        for (size, front) in [
            (Vec2::new(390.0, 844.0), false),
            (Vec2::new(430.0, 932.0), false),
            (Vec2::new(390.0, 844.0), true),
            (Vec2::new(1280.0, 720.0), false),
        ] {
            for yaw in [0.0, 1.2, 3.1] {
                let p = Poses {
                    layout: &l,
                    scale: 1.0,
                    yaw,
                    aspect: size.x / size.y,
                    zoom: 1.0,
                };
                let pose = p.pose(
                    View::Dress {
                        front,
                        face: false,
                        part: None,
                    },
                    &Orbit::default(),
                );
                for (i, s) in p.spots().iter().enumerate() {
                    let at = pose.to_screen(size, *s).expect("in front");
                    assert!(
                        at.x > 0.0 && at.x < size.x && at.y > 0.0 && at.y < size.y * 0.92,
                        "{size} front {front} yaw {yaw}: marker {i} at {at}"
                    );
                }
            }
        }
    }

    #[test]
    fn moves_are_eased_and_never_cut() {
        let l = layout();
        let p = Poses {
            layout: &l,
            scale: 1.0,
            yaw: 0.0,
            aspect: 16.0 / 9.0,
            zoom: 1.0,
        };
        let o = Orbit::default();
        let mut m = CameraMachine::new(View::Overview, p.pose(View::Overview, &o));
        let start = m.pose(p.pose(View::Overview, &o));
        m.go(View::Stand, start);
        // The first frame after the change still shows where it was.
        assert_eq!(m.pose(p.pose(View::Stand, &o)), start);
        let mut last = start;
        let mut frames = 0;
        while m.moving() {
            m.update(1.0 / 60.0);
            let now = m.pose(p.pose(View::Stand, &o));
            // No jumps: at most a few centimetres per frame.
            assert!(now.eye.distance(last.eye) < 0.2, "{frames}");
            last = now;
            frames += 1;
        }
        assert!((35..=37).contains(&frames), "0.6 s at 60 fps: {frames}");
        assert_eq!(last, p.pose(View::Stand, &o));
        // Going to the same view again does not restart the move.
        m.go(View::Stand, last);
        assert!(!m.moving());
    }

    fn poses(l: &Layout, aspect: f32) -> Poses<'_> {
        Poses {
            layout: l,
            scale: 1.0,
            yaw: 0.0,
            aspect,
            zoom: 1.0,
        }
    }

    /// The start room (spec 3.2.8): from 4:3 to ultrawide the three places
    /// on the front wall are whole in the picture, right of the list, and
    /// large enough to read; the eye stays in the room.
    #[test]
    fn the_rooms_wall_shows_its_three_places_beside_the_list() {
        use ocw_assets::workshop::{WALL_OBJECT, layout};
        for bikes in [1, 6, 24] {
            let l = layout(bikes);
            for aspect in [4.0 / 3.0, 1.6, 16.0 / 9.0, 21.0 / 9.0, 32.0 / 9.0] {
                let p = poses(&l, aspect).pose(View::Home, &Orbit::default());
                let (lo, hi) = l.camera_box();
                assert!(p.eye.cmpge(lo).all() && p.eye.cmple(hi).all(), "{}", p.eye);
                let list = ROOM_LIST_VH / (100.0 * aspect) * 2.0 - 1.0;
                for at in l.wall_places() {
                    let corner = |x: f32, y: f32| {
                        let c = Vec3::new(x * WALL_OBJECT.x, y * WALL_OBJECT.y, 0.0) * 0.5;
                        p.project(aspect, at + c).expect("in front")
                    };
                    let (a, b) = (corner(1.0, 1.0), corner(-1.0, -1.0));
                    let what = format!("{bikes} bikes, {aspect}: {a} {b}");
                    assert!(a.x > list + 0.01 && b.x < 0.99, "{what}");
                    assert!(a.y < 0.85 && b.y > -0.85, "{what}");
                    // At least a seventh of the window's height tall (4:3),
                    // from 16:9 on more than a fifth.
                    let least = if aspect < 1.7 { 1.0 / 7.0 } else { 0.2 };
                    assert!((a.y - b.y) * 0.5 > least, "{what}");
                }
            }
        }
    }

    /// *Open rooms* (stage 5): the board is whole and free beside the page's
    /// panels from 4:3 to ultrawide, and larger than from the list; there
    /// its rooms' names can be read from the sofa (ten-foot rule: 2.5 % of
    /// the picture's height).
    #[test]
    fn the_board_and_the_calendar_stand_beside_their_pages() {
        use ocw_assets::workshop::{WALL_OBJECT, layout, room_board, wall_calendar};
        for (view, place, letters) in [
            (View::Rooms, room_board::PLACE, room_board::row_text_m()),
            (
                View::Planned,
                wall_calendar::PLACE,
                wall_calendar::next_text_m(),
            ),
        ] {
            for bikes in [1, 6, 24] {
                let l = layout(bikes);
                for aspect in [4.0 / 3.0, 1.6, 16.0 / 9.0, 21.0 / 9.0, 32.0 / 9.0] {
                    let ps = poses(&l, aspect);
                    let p = ps.pose(view, &Orbit::default());
                    let (lo, hi) = l.camera_box();
                    let what = format!("{view:?}, {bikes} bikes, {aspect}");
                    assert!(
                        p.eye.cmpge(lo).all() && p.eye.cmple(hi).all(),
                        "{what}: {}",
                        p.eye
                    );
                    let at = l.wall_places()[place];
                    let high = |p: Pose, h: f32| {
                        let y = |d: f32| p.project(aspect, at + Vec3::Y * d).unwrap().y;
                        (y(h * 0.5) - y(-h * 0.5)) * 0.5
                    };
                    let corner = |x: f32, y: f32| {
                        let c = Vec3::new(x * WALL_OBJECT.x, y * WALL_OBJECT.y, 0.0) * 0.5;
                        p.project(aspect, at + c).expect("in front")
                    };
                    let (a, b) = (corner(1.0, 1.0), corner(-1.0, -1.0));
                    let n = if ocw_render::menu_beside::fits(aspect) {
                        2.0
                    } else {
                        1.0
                    };
                    let panels = n * ROOM_LIST_VH / (100.0 * aspect) * 2.0 - 1.0;
                    assert!(a.x > panels && b.x < 1.0, "{what}: {a} {b}, {panels}");
                    assert!(a.y < 0.9 && b.y > -0.9, "{what}: {a} {b}");
                    let home = ps.pose(View::Home, &Orbit::default());
                    assert!(high(p, 1.0) > high(home, 1.0), "{what}");
                    let text = high(home, letters);
                    let least = match aspect {
                        a if a < 1.5 => 0.018,
                        a if a < 1.7 => 0.024,
                        _ => 0.025,
                    };
                    assert!(text >= least, "{what}: letters of {text}");
                }
            }
        }
    }

    /// The flight at the app's start: 4 s, steady at both ends, no jump at
    /// its end, never through a wall, a bike or the stand, never faster than
    /// a calm turn of the head; past the bikes, ending at the wall.
    #[test]
    fn the_start_flight_goes_past_the_bikes_and_ends_at_the_wall() {
        use ocw_assets::workshop::layout;
        for bikes in [1, 3, 6, 12, 24] {
            let l = layout(bikes);
            for aspect in [4.0 / 3.0, 16.0 / 9.0, 21.0 / 9.0] {
                let ps = poses(&l, aspect);
                let (lo, hi) = l.camera_box();
                let n = (START_FLIGHT_S * 60.0) as usize;
                let at = |i: usize| ps.start_flight(i as f32 / n as f32);
                let dir = |p: Pose| (p.target - p.eye).normalize();
                assert_eq!(at(n), ps.pose(View::Home, &Orbit::default()));
                // The bikes' wall in the picture first.
                assert!(dir(at(0)).z < -0.3);
                let (mut fast, mut turn) = (0.0_f32, 0.0_f32);
                for i in 0..n {
                    let (a, b) = (at(i), at(i + 1));
                    let what = format!("{bikes} bikes, {aspect}, frame {i}: {}", a.eye);
                    assert!(a.eye.cmpge(lo).all() && a.eye.cmple(hi).all(), "{what}");
                    fast = fast.max(a.eye.distance(b.eye) * 60.0);
                    turn = turn.max(dir(a).angle_between(dir(b)) * 60.0);
                    // The bike on the stand (its box) and the stand's post.
                    let stand = l.stand_bike.0;
                    let near = a.eye.clamp(
                        stand + Vec3::new(-0.95, 0.0, -0.45),
                        stand + Vec3::new(0.95, 1.2, 0.3),
                    );
                    assert!(a.eye.distance(near) > 0.5, "{what}: the stand");
                    // The hung bikes reach 1.3 m out from the wall.
                    assert!(a.eye.z > ocw_assets::workshop::BACK_WALL_Z + 1.7, "{what}");
                    // The bench along the left wall.
                    assert!(a.eye.x > lo.x + 0.7, "{what}: the bench");
                }
                assert!(fast < 5.0, "{bikes}, {aspect}: {fast} m/s");
                assert!(turn < 1.4, "{bikes}, {aspect}: {turn} rad/s");
                // At rest at both ends: the first and the last tenth of a
                // second move by millimetres.
                for (a, b) in [(at(0), at(6)), (at(n - 6), at(n))] {
                    assert!(a.eye.distance(b.eye) < 0.01);
                    assert!(dir(a).angle_between(dir(b)) < 0.01);
                }
            }
        }
    }

    /// From the start room's wall into the workshop and back the camera
    /// turns round: the point looked at never passes through the eye.
    #[test]
    fn between_the_rooms_wall_and_the_workshop_the_camera_turns() {
        let l = layout();
        let ps = poses(&l, 16.0 / 9.0);
        let o = Orbit::default();
        for (from, to) in [
            (View::Home, View::Overview),
            (View::Home, View::Mirror),
            (View::Rooms, View::Overview),
            (View::Planned, View::Overview),
            (View::Stand, View::Home),
            (View::PhotoWall, View::Home),
        ] {
            let mut m = CameraMachine::new(from, ps.pose(from, &o));
            m.go(to, ps.pose(from, &o));
            let dir = |p: Pose| (p.target - p.eye).normalize();
            let mut last = m.pose(ps.pose(to, &o));
            assert!(dir(last).angle_between(dir(ps.pose(from, &o))) < 1e-2);
            while m.moving() {
                m.update(1.0 / 60.0);
                let now = m.pose(ps.pose(to, &o));
                let turn = dir(now).angle_between(dir(last));
                assert!(turn < 0.09, "{from:?} -> {to:?}: {turn} in a frame");
                assert!(now.eye.distance(now.target) > 0.8);
                last = now;
            }
            assert_eq!(last, ps.pose(to, &o));
        }
    }

    #[test]
    fn the_orbit_keeps_its_limits_and_coasts() {
        let mut o = Orbit::default();
        o.zoom(100.0);
        assert_eq!(o.dist, MIN_DIST);
        o.zoom(-100.0);
        assert_eq!(o.dist, MAX_DIST);
        o.turn(Vec2::new(0.0, 10.0), 0.0);
        assert_eq!(o.pitch, MAX_PITCH);
        o.turn(Vec2::new(0.0, -10.0), 0.0);
        assert_eq!(o.pitch, MIN_PITCH);
        // A flick coasts for 0.3 s, then stops.
        let mut o = Orbit::default();
        o.turn(Vec2::new(0.1, 0.0), 1.0 / 60.0);
        let after_flick = o.yaw;
        for _ in 0..10 {
            o.update(1.0 / 60.0);
        }
        assert!(o.yaw > after_flick, "inertia");
        for _ in 0..30 {
            o.update(1.0 / 60.0);
        }
        assert!(!o.spinning());
        let still = o.yaw;
        o.update(1.0 / 60.0);
        assert_eq!(o.yaw, still);
        // The eye is at the orbit's distance from the centre.
        let c = Vec3::new(1.0, 1.0, 1.0);
        assert!((o.eye(c).distance(c) - o.dist).abs() < 1e-4);
    }

    #[test]
    fn every_view_looks_at_its_place() {
        let l = layout();
        let p = Poses {
            layout: &l,
            scale: 1.0,
            yaw: 0.0,
            aspect: 16.0 / 9.0,
            zoom: 1.0,
        };
        let o = Orbit::default();
        let aspect = 16.0 / 9.0;
        // The stand bike is in the middle of the overview and the stand view.
        for v in [View::Overview, View::Stand] {
            let n = p.pose(v, &o).project(aspect, p.stand_centre()).unwrap();
            assert!(n.x.abs() < 0.3 && n.y.abs() < 0.6, "{v:?}: {n}");
        }
        // Each hook's bike is in the middle of its wall view.
        for (i, h) in l.hooks.iter().enumerate() {
            let n = p.pose(View::Wall(i), &o).project(aspect, h.bike.0).unwrap();
            assert!(n.length() < 0.3, "hook {i}: {n}");
        }
        // A part close-up puts the part at the left third.
        let anchor = p.stand_centre() + Vec3::new(0.3, 0.1, 0.0);
        let n = p
            .pose(View::Part(anchor), &o)
            .project(aspect, anchor)
            .unwrap();
        assert!((-0.6..-0.15).contains(&n.x) && n.y.abs() < 0.1, "{n}");
        for v in [View::Bench, View::Mirror] {
            let pose = p.pose(v, &o);
            assert!(pose.eye.distance(pose.target) > 1.0, "{v:?}");
        }
    }

    /// The face close-up at the mirror (spec §14 Phase 4, 4N): the head
    /// left of the middle and filling much of the picture (for a short and
    /// a tall rider), the eye between the rider and the glass, in front of
    /// the face.
    #[test]
    fn the_face_close_up_frames_the_head() {
        let l = layout();
        let o = Orbit::default();
        let aspect = 16.0 / 9.0;
        let (glass, _) = l.mirror_glass();
        for scale in [0.85, 1.0, 1.15] {
            let p = Poses {
                layout: &l,
                scale,
                yaw: 0.0,
                aspect,
                zoom: 1.0,
            };
            let head = p.head();
            for front in [false, true] {
                let pose = p.pose(
                    View::Dress {
                        front,
                        face: true,
                        part: None,
                    },
                    &o,
                );
                let seen = head;
                let c = pose.project(aspect, seen).unwrap();
                assert!(
                    (c.x - FACE_SCREEN_X).abs() < 0.1 && c.y.abs() < 0.2,
                    "{scale} {front}: {c}"
                );
                let top = pose.project(aspect, seen + Vec3::Y * 0.17).unwrap();
                let chin = pose.project(aspect, seen - Vec3::Y * 0.17).unwrap();
                assert!(
                    top.y - chin.y > 0.7 && top.y < 1.0 && chin.y > -1.0,
                    "{scale} {front}: {top} {chin}"
                );
                assert!(
                    pose.eye.x < glass.x - 0.05 && pose.eye.x > head.x + 0.5,
                    "{scale}"
                );
                // The close-up differs from the whole-rider view.
                let whole = p.pose(
                    View::Dress {
                        front,
                        face: false,
                        part: None,
                    },
                    &o,
                );
                assert!(whole.fov > pose.fov);
            }
        }
    }

    #[test]
    fn projection_matches_the_window() {
        let pose = Pose::new(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO);
        let size = Vec2::new(1920.0, 1080.0);
        let c = pose.to_screen(size, Vec3::ZERO).unwrap();
        assert!(c.distance(size / 2.0) < 1e-3);
        // Right is right, up is up (screen y grows downwards).
        let r = pose.to_screen(size, Vec3::X).unwrap();
        let u = pose.to_screen(size, Vec3::Y).unwrap();
        assert!(r.x > c.x && u.y < c.y);
        assert!(pose.project(1.0, Vec3::new(0.0, 0.0, 10.0)).is_none());
    }
}
