//! The workshop's small pictures (spec 14 Phase 4, 4B *Tiles*, 4N, 4T): of
//! the bikes and their parts ([`crate::thumb_shots`]: what each shows) and
//! of the rider with a look or a garment ([`RiderThumb`]), renderings of the
//! real models, made off screen under a light of their own – rendered
//! **once** into an image and kept ([`Thumbnails`]: least recently used out
//! beyond [`CACHE_SIZE`]). A camera draws a picture for a few frames
//! ([`FRAMES_PER_THUMB`] for a new view, `REPEAT_FRAMES` for another look
//! in a ready view, at most [`AT_ONCE`] cameras at a time), then it,
//! its lights and the model go and only the image stays. Until then the
//! picture is not shown ([`ThumbCache::ready`]): its place has the
//! picture's own ground ([`ground`]) and three loading dots.
//!
//! The bookkeeping ([`ThumbCache`]) and the framings are pure and tested
//! without a GPU; [`ThumbnailPlugin`] spawns the cameras.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, RenderTarget};
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use ocw_assets::pose::nodes as rider_nodes;
use ocw_core::{ProfileId, Rgb, RiderLook};

use crate::gear::GearMaterial;
use crate::thumb_shots::{self, Stage};
use crate::workshop::BikeModels;

/// The thumbnails' render layer (no other camera sees it).
pub const THUMB_LAYER: usize = 9;
/// Every picture's size (pixels, 3 : 2): about 90 x 60 px on a card, sharp
/// on a phone's screen.
pub const THUMB_SIZE: UVec2 = UVec2::new(240, 160);
/// Width over height.
pub const THUMB_ASPECT: f32 = THUMB_SIZE.x as f32 / THUMB_SIZE.y as f32;
/// Frames for a fresh camera setup. The first ones ask for the meshes
/// and pipelines.
pub const FRAMES_PER_THUMB: u32 = 14;
/// Another rider in the same framing still needs the upload, extraction
/// and drawing of its own model. Keep the five startup frames and allow
/// one more draw. A pipeline request restores the full settling period.
const REPEAT_FRAMES: u32 = FRAMES_PER_THUMB - SETTLED_FRAMES + 1;
/// Its last frames wait while the graphics card still compiles: a picture
/// closed before its pipelines were there stayed empty for good.
pub const SETTLED_FRAMES: u32 = 9;
/// … but never longer than this many frames (something always compiling).
pub const MAX_HELD_FRAMES: u32 = 3600;
/// Thumbnail cameras at a time.
pub const AT_ONCE: usize = 6;
/// Thumbnails kept (the least recently used beyond go).
pub const CACHE_SIZE: usize = 160;
/// Thumbnails kept on phones and WebGL 2 (48 × 240 × 160 × 4 B: 7 MB instead of
/// 160's 24 MB; a picker's tiles and the last one's still fit).
pub const CACHE_SIZE_GL: usize = 48;
/// The thumbnail camera's vertical field of view (rad).
pub const FOV_Y: f32 = 0.5;

/// The helmet taken off (spec §14 Phase 4, 4N Q28): the pseudo kit id
/// of `ocw_assets::rider::HELMET_OFF`, for the crates without the assets.
pub const HELMET_OFF: &str = ocw_assets::rider::HELMET_OFF;

/// What a thumbnail shows: a bike part, or the rider with a look.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ThumbKey {
    Part(PartThumb),
    Rider(RiderThumb),
}

impl ThumbKey {
    /// Keep the camera and its render target fixed. These two portraits
    /// have room on each side, so the grid can show a larger face or
    /// torso by cropping just the background. The card grows vertically
    /// in proportion, preserving the width of the jaw and shoulders.
    fn crop(&self) -> Option<Rect> {
        let Self::Rider(r) = self else { return None };
        let width = match r.shot {
            RiderShot::FaceFront => 156.0,
            RiderShot::Figure => 184.0,
            _ => return None,
        };
        let size = THUMB_SIZE.as_vec2();
        Some(Rect::from_center_size(size * 0.5, Vec2::new(width, size.y)))
    }

    pub(super) fn card_aspect(&self) -> f32 {
        self.crop().map_or(THUMB_ASPECT, |r| r.width() / r.height())
    }
}

/// The rider's stage: a cool grey between dark hair and white cloth.
const RIDER: Stage = Stage {
    ground: Color::srgb(0.50, 0.55, 0.61),
    key: 1500.0,
    edge: 1300.0,
    ambient: 420.0,
};

/// A front portrait needs the same modelling light as the mirror.
/// Too much fill flattens the cheekbones and washes out the eyes on
/// the smaller cards. Keep the rim light for dark hair and fabrics.
const PORTRAIT: Stage = Stage {
    key: 1080.0,
    edge: 980.0,
    ambient: 190.0,
    ..RIDER
};

/// The ground of the picture `key`: what its place shows until it is there.
pub fn ground(key: &ThumbKey) -> Color {
    match key {
        ThumbKey::Part(_) => thumb_shots::PARTS.ground,
        ThumbKey::Rider(_) => RIDER.ground,
    }
}

/// The rider standing with a look (spec §14 Phase 4, 4N): a character
/// tile's picture – keyed by the whole look, the worn kit and the shot,
/// so each choice (and each combination with the rest of the look) is
/// rendered once.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RiderThumb {
    pub look: RiderLook,
    /// The worn kit's models (`ocw_assets::bikes` variant ids: helmet,
    /// cap, gloves …).
    pub kit: Vec<String>,
    pub shot: RiderShot,
}

/// What a character thumbnail frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RiderShot {
    /// The head from a three-quarter view (skin, age).
    Face,
    /// The head straight from the front (face shapes, eyes, lips).
    FaceFront,
    /// The eyes from the front (glasses).
    Glasses,
    /// The head mostly from the side (helmets, hats, caps).
    Helmet,
    /// The hair from the side, down to the shoulders …
    Hair,
    /// … and from behind, for what is tied or braided there.
    HairBack,
    /// Mouth and chin (moustaches, beards).
    Beard,
    /// The standing rider from head to thighs.
    Body,
    /// Compare builds at the same scale from the shoulders to the hips.
    Figure,
    /// The collar to the thighs with both arms (jerseys: the length of the
    /// sleeves, the suit's legs).
    Torso,
    /// The chest (the jersey's designs).
    Chest,
    /// One hand (gloves).
    Hands,
    /// The legs from the waist to the calves (shorts, tights).
    Legs,
    /// The shins and feet (socks).
    Socks,
    /// The shoes.
    Feet,
}

impl RiderShot {
    pub const ALL: [Self; 15] = [
        Self::Face,
        Self::FaceFront,
        Self::Glasses,
        Self::Helmet,
        Self::Hair,
        Self::HairBack,
        Self::Beard,
        Self::Body,
        Self::Figure,
        Self::Torso,
        Self::Chest,
        Self::Hands,
        Self::Legs,
        Self::Socks,
        Self::Feet,
    ];

    /// The hair style `i` from where it can be told apart.
    pub fn of_hair(i: u8) -> Self {
        use ocw_core::character::{HAIR_STYLES, hair_swings};
        if hair_swings(i)
            || matches!(
                HAIR_STYLES.get(usize::from(i)).copied(),
                Some(
                    "Bun"
                        | "Low bun"
                        | "Locs tied back"
                        | "Cornrows"
                        | "Messy bun"
                        | "Braided bun"
                        | "Half-up"
                )
            )
        {
            Self::HairBack
        } else {
            Self::Hair
        }
    }
}

/// A part's model in a slot of a bike of a profile, in a frame paint.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PartThumb {
    pub profile: ProfileId,
    /// One of `ocw_assets::bikes::HOTSPOT_SLOTS` ("frame": the whole bike),
    /// or [`thumb_shots::FRAMESET`].
    pub slot: String,
    /// The part's model (`ocw_assets::bikes` variant id, or "stock").
    pub model: String,
    pub paint: Rgb,
}

/// Where a thumbnail is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbState {
    /// Waiting for a camera.
    Queued,
    /// Its camera renders for this many more frames.
    Rendering(u32),
    /// Rendered: the image is kept, nothing more is drawn.
    Done,
}

#[derive(Debug, Clone)]
struct Entry<H> {
    handle: H,
    state: ThumbState,
    used: u64,
    /// Frames its last ones waited for the pipelines.
    held: u32,
}

/// The thumbnails' bookkeeping (pure; `H` is the image handle).
#[derive(Debug, Clone)]
pub struct ThumbCache<H> {
    entries: HashMap<ThumbKey, Entry<H>>,
    queue: VecDeque<ThumbKey>,
    clock: u64,
    cap: usize,
    /// Renders started so far (each key once while it is kept).
    pub renders: usize,
}

impl<H: Clone> Default for ThumbCache<H> {
    fn default() -> Self {
        Self::new(CACHE_SIZE)
    }
}

impl<H: Clone> ThumbCache<H> {
    pub fn new(cap: usize) -> Self {
        Self {
            entries: HashMap::new(),
            queue: VecDeque::new(),
            clock: 0,
            cap: cap.max(1),
            renders: 0,
        }
    }

    /// The image of `key`: the kept one, or a new one from `make` queued
    /// for rendering.
    pub fn request(&mut self, key: &ThumbKey, make: impl FnOnce() -> H) -> H {
        self.clock += 1;
        if let Some(e) = self.entries.get_mut(key) {
            e.used = self.clock;
            return e.handle.clone();
        }
        let handle = make();
        self.entries.insert(
            key.clone(),
            Entry {
                handle: handle.clone(),
                state: ThumbState::Queued,
                used: self.clock,
                held: 0,
            },
        );
        self.queue.push_back(key.clone());
        self.evict();
        handle
    }

    /// The state of `key` (`None`: not kept).
    pub fn state(&self, key: &ThumbKey) -> Option<ThumbState> {
        self.entries.get(key).map(|e| e.state)
    }

    /// Whether the picture of `key` is there to be shown.
    pub fn ready(&self, key: &ThumbKey) -> bool {
        self.state(key) == Some(ThumbState::Done)
    }

    /// Keep a finished picture in sight ahead of pictures scrolled past.
    fn visible(&mut self, key: &ThumbKey) -> Option<&H> {
        let entry = self.entries.get_mut(key)?;
        if entry.state != ThumbState::Done {
            return None;
        }
        self.clock += 1;
        entry.used = self.clock;
        Some(&entry.handle)
    }

    /// Of the pictures still waiting for a camera only `seen` stay: leafed
    /// past, a picture is not made.
    pub fn only_waiting(&mut self, seen: &[ThumbKey]) {
        let entries = &mut self.entries;
        self.queue.retain(|k| {
            let stays = seen.contains(k);
            if !stays {
                entries.remove(k);
            }
            stays
        });
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// The active limit, including any phone budget supplied by the app.
    pub fn capacity(&self) -> usize {
        self.cap
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Keeps at most `cap` (the least recently used beyond go at once).
    pub fn set_cap(&mut self, cap: usize) {
        let cap = cap.max(1);
        if cap != self.cap {
            self.cap = cap;
            self.evict();
        }
    }

    /// The renders waiting for a camera.
    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    /// The renders under way.
    pub fn rendering(&self) -> usize {
        self.entries
            .values()
            .filter(|e| matches!(e.state, ThumbState::Rendering(_)))
            .count()
    }

    /// Only a finished rider picture warms the same view. In particular
    /// the first two faces on WebGL 2 can both be compiling. A bike,
    /// another angle or a picture that timed out tells us nothing.
    fn frames_for(&self, key: &ThumbKey) -> u32 {
        if let ThumbKey::Rider(wanted) = key
            && self.entries.iter().any(|(k, e)| {
                e.state == ThumbState::Done
                    && e.held < MAX_HELD_FRAMES
                    && matches!(k, ThumbKey::Rider(r) if r.shot == wanted.shot)
            })
        {
            REPEAT_FRAMES
        } else {
            FRAMES_PER_THUMB
        }
    }

    /// Starts the queued renders while fewer than `at_once` run: their
    /// keys and images (newest requests first: the tiles on screen now).
    pub fn start(&mut self, at_once: usize) -> Vec<(ThumbKey, H)> {
        let mut out = Vec::new();
        while self.rendering() < at_once {
            let Some(key) = self.queue.pop_back() else {
                break;
            };
            let frames = self.frames_for(&key);
            let Some(e) = self.entries.get_mut(&key) else {
                continue;
            };
            if e.state != ThumbState::Queued {
                continue;
            }
            e.state = ThumbState::Rendering(frames);
            self.renders += 1;
            out.push((key, e.handle.clone()));
        }
        out
    }

    /// One frame rendered: the renders that are done now (their cameras
    /// go). While pipelines are `compiling` the last [`SETTLED_FRAMES`] of a
    /// render do not count.
    pub fn frame(&mut self, compiling: bool) -> Vec<ThumbKey> {
        let mut done = Vec::new();
        for (k, e) in &mut self.entries {
            if let ThumbState::Rendering(n) = e.state {
                if compiling && n <= SETTLED_FRAMES && e.held < MAX_HELD_FRAMES {
                    // Even a new pipeline first seen on the last frame
                    // needs time to draw. Re-arm once, so intermittent
                    // background compilation cannot start us over and over.
                    if e.held == 0 {
                        e.state = ThumbState::Rendering(SETTLED_FRAMES);
                    }
                    e.held += 1;
                } else if n <= 1 {
                    e.state = ThumbState::Done;
                    done.push(k.clone());
                } else {
                    e.state = ThumbState::Rendering(n - 1);
                }
            }
        }
        done
    }

    /// Drops the least recently used finished or waiting thumbnails
    /// beyond the cap (never one being rendered).
    fn evict(&mut self) {
        while self.entries.len() > self.cap {
            let Some(old) = self
                .entries
                .iter()
                .filter(|(_, e)| !matches!(e.state, ThumbState::Rendering(_)))
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.entries.remove(&old);
            self.queue.retain(|k| *k != old);
        }
    }
}

/// The points fill this share of the view at most (a margin all round).
const FILL: f32 = 0.92;

/// The camera looking along −`dir` (unit vector from the subject to the
/// camera) that sees all `points` in a picture `aspect` wide over high
/// with the [`FILL`] margin: (eye, target). As close as they fit (at least
/// `min_d` from them), then shifted across the view so that their
/// projection's box is centred in the picture both ways – no empty side.
pub fn fit_view(points: &[Vec3], dir: Vec3, min_d: f32, aspect: f32) -> (Vec3, Vec3) {
    let fwd = -dir;
    let right = fwd.cross(Vec3::Y).normalize();
    let up = right.cross(fwd);
    let c = points.iter().copied().sum::<Vec3>() / points.len().max(1) as f32;
    // Each point across (right, up) and in depth from c.
    let pts: Vec<(Vec2, f32)> = points
        .iter()
        .map(|p| {
            let q = *p - c;
            (Vec2::new(q.dot(right), q.dot(up)), q.dot(fwd))
        })
        .collect();
    let ky = (FOV_Y * 0.5).tan() * FILL;
    let k = Vec2::new(ky * aspect, ky);
    let range = |axis: usize| {
        pts.iter().fold((f32::MAX, f32::MIN), |(lo, hi), (h, _)| {
            (lo.min(h[axis]), hi.max(h[axis]))
        })
    };
    // The least distance at which every point fits along `axis` with the
    // view's axis at offset `a` (convex in `a`).
    let need = |axis: usize, a: f32| {
        pts.iter()
            .map(|(h, z)| (h[axis] - a).abs() / k[axis] - z)
            .fold(f32::MIN, f32::max)
    };
    let least = |axis: usize| {
        let (mut lo, mut hi) = range(axis);
        for _ in 0..80 {
            let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
            if need(axis, m1) <= need(axis, m2) {
                hi = m2;
            } else {
                lo = m1;
            }
        }
        need(axis, 0.5 * (lo + hi))
    };
    let nearest = pts.iter().map(|(_, z)| -z).fold(f32::MIN, f32::max) + 0.05;
    let d = least(0).max(least(1)).max(min_d).max(nearest).max(0.1);
    // At distance d: the offset that centres the projection along `axis`
    // (its leftmost and rightmost points equally far from the middle).
    let centre = |axis: usize| {
        let (mut lo, mut hi) = range(axis);
        let off = |a: f32| {
            let (mn, mx) = pts.iter().fold((f32::MAX, f32::MIN), |(mn, mx), (h, z)| {
                let x = (h[axis] - a) / (z + d);
                (mn.min(x), mx.max(x))
            });
            mn + mx
        };
        for _ in 0..80 {
            let mid = 0.5 * (lo + hi);
            if off(mid) > 0.0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        0.5 * (lo + hi)
    };
    let target = c + right * centre(0) + up * centre(1);
    (target + dir * d, target)
}

/// Half the height a head shot shows of a rider of the default height
/// (m): the head – chin to crown with the hair about 0.2 m (measured in
/// the rendered tiles, 2026-11-17) – fills about 70 % of the square
/// picture, with room for a helmet or a bun.
pub const HEAD_SHOT_HALF: f32 = 0.145;

/// Half the head's height, chin to crown, of a rider of the default
/// height (m).
pub const HEAD_HALF: f32 = 0.1;

/// The middle of the head of a rider `scale` times the default height
/// standing at ease with `hunch` (the age's, `Age::idle_hunch`), the feet
/// at the origin (as the thumbnails stand it): from the rider rig's pose,
/// halfway between the chin and the crown, so a short, tall or hunched
/// rider's head is framed where it is.
pub fn head_centre(scale: f32, hunch: f32) -> Vec3 {
    let rig = ocw_assets::shipped::rider_rig();
    let p = ocw_assets::pose::idle_aged(&rig, 0.0, hunch);
    let torso = p.pelvis.1 * p.torso;
    let head = p.pelvis.0 + p.pelvis.1 * rig.torso + torso * rig.head_joint(p.head);
    // The head's middle, halfway between chin and crown, in the head's
    // frame over the neck's joint – calibrated against the rendered tiles
    // (2026-11-17: the eyes show about 0.165 m over the neck's joint, the
    // head's middle at their height; 0.10 m put the head high in the
    // picture, a fixed 1.66 m a little low); from the head's joint
    // (`HEAD_JOINT` above the neck's, bug 2026-11-28) that much less.
    let j = ocw_assets::rider::HEAD_JOINT;
    let mid = head + torso * p.head * Vec3::new(0.0, 0.158 - j[1], -0.02 - j[2]);
    // The model's root is at the hips, the feet `leg - cleat.y` below.
    (mid + Vec3::Y * (rig.leg() - rig.cleat.y)) * scale
}

/// The middle of the drive side's hand of the rider `c` standing at ease,
/// the feet at the origin.
fn hand(c: &ocw_core::Character) -> Vec3 {
    let nodes = crate::workshop::standing_nodes(standing_root(c), c, 0.0);
    let at = |n: &str| {
        let i = ocw_assets::shipped::rider_model().node(n)?;
        Some(nodes.get(i)?.transform_point3(Vec3::ZERO))
    };
    let (wrist, elbow) = (at(rider_nodes::HAND[1]), at(rider_nodes::FOREARM[1]));
    match (wrist, elbow) {
        (Some(w), Some(e)) => w + (w - e).normalize_or(Vec3::NEG_Y) * 0.065,
        _ => Vec3::new(0.2, 0.8, 0.0) * c.scale(),
    }
}

/// The rider's root, standing with the feet at the origin.
fn standing_root(c: &ocw_core::Character) -> Transform {
    let rig = ocw_assets::shipped::rider_rig();
    // (The model's root is at the hips.)
    let sole = rig.leg() - rig.cleat.y;
    let scale = c.scale();
    Transform::from_xyz(0.0, sole * scale, 0.0).with_scale(Vec3::splat(scale))
}

/// The character thumbnail camera for `shot` of the rider `c` standing at
/// ease, the feet at the origin, facing −Z: (eye, target).
pub fn rider_framing(c: &ocw_core::Character, shot: RiderShot) -> (Vec3, Vec3) {
    let c = c.validated();
    let scale = c.scale();
    let half = (FOV_Y * 0.5).tan();
    // From the rider's front (−Z), turned towards its right (+X) by `a`.
    let from = |a: f32, up: f32| Vec3::new(a.sin(), up, -a.cos()).normalize();
    let head = head_centre(scale, c.age.idle_hunch());
    let near = |up: f32| head + Vec3::Y * up * scale;
    let body = |up: f32| Vec3::Y * up * scale;
    // (Where, half the height shown, from where.)
    let (at, radius, dir) = match shot {
        RiderShot::Face => (head, HEAD_SHOT_HALF, from(0.6, 0.08)),
        RiderShot::FaceFront => (head, 0.122, from(0.0, 0.025)),
        RiderShot::Glasses => (near(0.005), 0.080, from(0.30, 0.06)),
        RiderShot::Helmet => (near(0.035), 0.158, from(1.05, 0.10)),
        // A little above the hairline, close enough to tell a crew cut
        // from a buzz cut. Leave room for the ends on longer styles.
        RiderShot::Hair
            if matches!(
                ocw_core::character::HAIR_STYLES[usize::from(c.hair)],
                "Short"
                    | "Buzz cut"
                    | "Bald"
                    | "Shaved"
                    | "Crew cut"
                    | "Short textured"
                    | "Side part"
                    | "Short curly"
                    | "Pixie"
            ) =>
        {
            (near(0.012), 0.15, from(1.05, 0.39))
        }
        RiderShot::Hair => (near(-0.045), 0.205, from(0.95, 0.10)),
        RiderShot::HairBack => (near(-0.045), 0.205, from(2.45, 0.16)),
        RiderShot::Beard => (near(-0.050), 0.090, from(0.40, 0.02)),
        // Head to thighs: where the shapes and bodies differ.
        RiderShot::Body => (body(1.22), 0.62, from(0.35, 0.12)),
        // The small cards need to show the differences between the builds.
        // Leave headwear and most of the legs to the full-length mirror.
        RiderShot::Figure => (body(1.17), 0.405, from(0.13, 0.02)),
        // Keep the near sleeve visible: the aero jersey reaches the elbow.
        RiderShot::Torso => (body(1.10), 0.42, from(0.54, 0.12)),
        RiderShot::Chest => (body(1.24), 0.31, from(0.25, 0.08)),
        RiderShot::Hands => (hand(&c), 0.125, from(0.75, 0.12)),
        RiderShot::Legs => (body(0.66), 0.43, from(0.40, 0.08)),
        RiderShot::Socks => (body(0.20), 0.225, from(0.75, 0.16)),
        RiderShot::Feet => (body(0.075) - Vec3::Z * 0.07, 0.165, from(0.85, 0.38)),
    };
    // (`hand` is already the rider's own size.)
    (at + dir * (radius * scale / half), at)
}

/// The thumbnails of the session (requested by the picker's tiles).
#[derive(Resource, Default)]
pub struct Thumbnails {
    pub cache: ThumbCache<Handle<Image>>,
    /// The entities of each render under way (camera, lights, model) and its
    /// spot.
    jobs: HashMap<ThumbKey, (Vec<Entity>, usize)>,
    materials: HashMap<Vec<u32>, Handle<GearMaterial>>,
    /// The rider model's meshes (uploaded once).
    rider_meshes: HashMap<usize, crate::workshop::NodeMeshes>,
    /// The renderer is WebGL 2 ([`crate::webgl::OnWebGl`]): the images in
    /// the canvas's format, the cameras without MSAA, fewer at a time
    /// ([`AT_ONCE_GL`]).
    pub on_gl: bool,
}

/// Thumbnail cameras at a time on WebGL 2 (a phone's GPU and memory).
pub const AT_ONCE_GL: usize = 2;

/// How the thumbnails are drawn on this renderer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThumbSetup {
    pub format: TextureFormat,
    pub at_once: usize,
    pub msaa: bevy::render::view::Msaa,
}

/// The thumbnails' setup on WebGL 2 or not (the user's iPhone, 2026-12-02:
/// selecting a part of the body in the dressing room – which opens its
/// tiles, each a thumbnail – closed the page).
pub fn thumb_setup(on_gl: bool) -> ThumbSetup {
    if on_gl {
        ThumbSetup {
            format: crate::webgl::target_format(true),
            at_once: AT_ONCE_GL,
            msaa: bevy::render::view::Msaa::Off,
        }
    } else {
        ThumbSetup {
            format: crate::webgl::target_format(false),
            at_once: AT_ONCE,
            msaa: bevy::render::view::Msaa::default(),
        }
    }
}

impl Thumbnails {
    /// The image of `key` (kept, or new and queued).
    pub fn image(&mut self, key: &ThumbKey, images: &mut Assets<Image>) -> Handle<Image> {
        let size = THUMB_SIZE;
        let format = thumb_setup(self.on_gl).format;
        self.cache.request(key, || {
            images.add(Image::new_target_texture(size.x, size.y, format, None))
        })
    }
}

/// A small picture in a page: its place is the picture's own ground until
/// the picture is there, then it comes up out of it. Asked for only while
/// it can be seen ([`show_pictures`]).
#[derive(Component, Debug, Clone)]
pub struct Picture {
    pub key: ThumbKey,
    /// How much of it shows (0 … 1).
    shown: f32,
}

/// How long a new picture takes to come up (s).
const COMES_UP: f32 = 0.12;

/// Three small dots on the picture's own ground. They use no image or
/// font and take part in neither layout nor picking on the card.
fn loading_mark(ready: bool) -> impl Bundle {
    let dot = || {
        (
            Node {
                width: percent(18),
                height: percent(100),
                border_radius: BorderRadius::MAX,
                ..default()
            },
            BackgroundColor(Color::srgb(0.15, 0.19, 0.24)),
            Pickable::IGNORE,
        )
    };
    (
        Node {
            position_type: PositionType::Absolute,
            left: percent(35),
            top: percent(46),
            width: percent(30),
            height: percent(8),
            justify_content: JustifyContent::SpaceBetween,
            ..default()
        },
        if ready {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        },
        Pickable::IGNORE,
        children![dot(), dot(), dot()],
    )
}

impl Thumbnails {
    /// The node parts of the picture `key`: one that is there already shows
    /// at once, whole (leafing back, a page drawn anew).
    pub fn picture(&mut self, key: &ThumbKey, images: &mut Assets<Image>) -> impl Bundle + use<> {
        let there = self.cache.ready(key);
        let mut image = if there {
            ImageNode::new(self.image(key, images))
        } else {
            ImageNode::default().with_color(Color::WHITE.with_alpha(0.0))
        };
        image.rect = key.crop();
        (
            image,
            BackgroundColor(ground(key)),
            Picture {
                key: key.clone(),
                shown: if there { 1.0 } else { 0.0 },
            },
            children![loading_mark(there)],
        )
    }
}

/// Whether something of a node at `place` is left by the clips it is under.
fn shows_through(clip: &bevy::ui::CalculatedClip, place: Rect) -> bool {
    match clip {
        bevy::ui::CalculatedClip::FullyClipped => false,
        bevy::ui::CalculatedClip::Rects(all) => all.iter().all(|c| {
            let [a, b] = [place.min, place.max].map(|p| c.world_to_clip_local.transform_point2(p));
            !Rect::from_corners(a, b).intersect(c.rect).is_empty()
        }),
    }
}

type PictureNode = (
    &'static mut Picture,
    &'static mut ImageNode,
    &'static Children,
    &'static ComputedNode,
    &'static UiGlobalTransform,
    Option<&'static bevy::ui::CalculatedClip>,
    &'static InheritedVisibility,
);

/// Asks for the pictures in sight, lets go of those that wait and are not
/// (any more), and brings a finished one up.
fn show_pictures(
    time: Res<Time>,
    mut thumbs: ResMut<Thumbnails>,
    dump: Res<ThumbDump>,
    images: Option<ResMut<Assets<Image>>>,
    mut marks: Query<&mut Visibility>,
    mut pictures: Query<PictureNode>,
) {
    let Some(mut images) = images else { return };
    let mut seen: Vec<ThumbKey> = dump.0.iter().map(|d| d.1.clone()).collect();
    // From the last to the first: the newest asked for is made first.
    let mut asked: Vec<(Vec2, ThumbKey)> = Vec::new();
    for (mut p, mut node, children, size, at, clip, visible) in &mut pictures {
        let place = Rect::from_center_size(at.translation, size.size());
        let in_sight =
            visible.get() && !place.is_empty() && clip.is_none_or(|c| shows_through(c, place));
        if !in_sight {
            // Only the cache should hold a texture after scrolling past it.
            if node.image != Handle::default() {
                node.image = Handle::default();
                node.color = Color::WHITE.with_alpha(0.0);
            }
            continue;
        }
        if let Some(image) = thumbs.cache.visible(&p.key) {
            if p.shown < 1.0 || node.image != *image {
                if p.shown == 0.0
                    && let Ok(mut mark) = marks.get_mut(children[0])
                {
                    *mark = Visibility::Hidden;
                }
                node.image = image.clone();
                p.shown = (p.shown + time.delta_secs() / COMES_UP).min(1.0);
                node.color = Color::WHITE.with_alpha(p.shown);
            }
            continue;
        }
        if p.shown > 0.0 {
            // The cache let go of this picture while it was out of sight.
            p.shown = 0.0;
            node.image = Handle::default();
            node.color = Color::WHITE.with_alpha(0.0);
            if let Ok(mut mark) = marks.get_mut(children[0]) {
                *mark = Visibility::Inherited;
            }
        }
        seen.push(p.key.clone());
        if thumbs.cache.state(&p.key).is_none() {
            asked.push((at.translation, p.key.clone()));
        }
    }
    thumbs.cache.only_waiting(&seen);
    asked.sort_by(|(a, _), (b, _)| {
        (b.y, b.x)
            .partial_cmp(&(a.y, a.x))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (_, key) in asked {
        thumbs.image(&key, &mut images);
    }
}

/// Renders the thumbnails ([`Thumbnails`]); added by the workshop.
pub struct ThumbnailPlugin;

impl Plugin for ThumbnailPlugin {
    fn build(&self, app: &mut App) {
        use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
        use clap::{Arg, Command};
        app.init_resource::<Thumbnails>()
            .init_resource::<ThumbDump>()
            .add_systems(
                PostUpdate,
                show_pictures.after(bevy::ui::UiSystems::PostLayout),
            )
            // Before the frame's transforms, visibility and asset events: a
            // model that came after them was drawn without some of its parts.
            .add_systems(Update, (render_thumbs, save_dumped).chain())
            .console_command(ConsoleCommand::new(
                Permission::Dev,
                Command::new("thumbs.dump")
                    .about("Render the bike stand's part thumbnails of every slot (the stock parts and every variant that fits) and save them as PNG files into DIR (checks of the framing)")
                    .arg(Arg::new("dir").required(true))
                    .arg(
                        Arg::new("profile")
                            .long("profile")
                            .value_parser(ProfileId::ALL.map(ProfileId::id))
                            .default_value("road"),
                    ),
                |world, m| {
                    let dir = PathBuf::from(m.get_one::<String>("dir").expect("required"));
                    let profile = m
                        .get_one::<String>("profile")
                        .and_then(|p| ProfileId::parse(p))
                        .unwrap_or_default();
                    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                    let keys = dump_keys(profile);
                    let n = keys.len();
                    world.resource_mut::<ThumbDump>().0.extend(
                        keys.into_iter()
                            .map(|(name, key)| (dir.join(format!("{name}.png")), key)),
                    );
                    Ok(format!("rendering {n} thumbnails into {}", dir.display()))
                },
            ));
    }
}

/// The part thumbnails [`dump_keys`] still to save (path, key).
#[derive(Resource, Default)]
struct ThumbDump(Vec<(PathBuf, ThumbKey)>);

/// The thumbnails of the `thumbs.dump` command: the stock parts of every
/// slot and every variant that fits the profile's bike, named
/// `<profile>-<slot>-<model>`, and with the road bike a rider in every shot (`rider-<shot>`),
/// the hair styles too (`rider-hair-<style>`).
fn dump_keys(profile: ProfileId) -> Vec<(String, ThumbKey)> {
    let bike = profile.bike();
    let mut out = Vec::new();
    for slot in ocw_assets::bikes::HOTSPOT_SLOTS {
        let variants = ocw_assets::bikes::VARIANTS
            .iter()
            .filter(|v| v.slot == slot && v.fits.contains(&bike))
            .map(|v| v.id);
        for model in std::iter::once("stock").chain(variants) {
            out.push((
                format!("{}-{slot}-{model}", profile.id()),
                ThumbKey::Part(PartThumb {
                    profile,
                    slot: slot.to_string(),
                    model: model.to_string(),
                    paint: Rgb(0x2a6fb0),
                }),
            ));
        }
    }
    let rider = |look: RiderLook, shot| {
        let kit = ["glasses-shield-full", "gloves-gel", "shoes-race"];
        ThumbKey::Rider(RiderThumb {
            look,
            kit: kit.map(String::from).to_vec(),
            shot,
        })
    };
    if profile != ProfileId::Road {
        return out;
    }
    for shot in RiderShot::ALL {
        let look = RiderLook::default();
        out.push((format!("rider-{shot:?}"), rider(look, shot)));
    }
    for i in 0..ocw_core::character::HAIR_STYLES.len() as u8 {
        let mut look = RiderLook::default();
        look.character.hair = i;
        out.push((
            format!("rider-hair-{i}"),
            rider(look, RiderShot::of_hair(i)),
        ));
    }
    out
}

/// Saves the dumped thumbnails as they are rendered (one screenshot of
/// each image in its camera's last frames).
fn save_dumped(world: &mut World) {
    let pending = std::mem::take(&mut world.resource_mut::<ThumbDump>().0);
    if pending.is_empty() {
        return;
    }
    let meta = crate::stamp::ShotMeta::of(world);
    let mut left = Vec::new();
    for (i, (path, key)) in pending.into_iter().enumerate() {
        // (Fewer at a time than are kept.)
        if i >= CACHE_SIZE_GL {
            left.push((path, key));
            continue;
        }
        let handle = world.resource_scope(|world, mut thumbs: Mut<Thumbnails>| {
            let mut images = world.resource_mut::<Assets<Image>>();
            let h = thumbs.image(&key, &mut images);
            // While its camera still draws into it (its last frames): a
            // screenshot of the image after the camera is gone reads black.
            matches!(thumbs.cache.state(&key), Some(ThumbState::Rendering(n)) if n <= 3)
                .then_some(h)
        });
        match handle {
            Some(h) => {
                world
                    .spawn(bevy::render::view::screenshot::Screenshot::image(h))
                    .observe(crate::stamp::save_shot(path, meta.clone()));
            }
            None => left.push((path, key)),
        }
    }
    world.resource_mut::<ThumbDump>().0 = left;
}

/// Where render spot `k` puts its bike (far from the workshop and from
/// each other: no thumbnail sees another's bike).
fn spot(k: usize) -> Vec3 {
    Vec3::new(4000.0 + 60.0 * k as f32, -2000.0, 0.0)
}

fn layer() -> RenderLayers {
    RenderLayers::layer(THUMB_LAYER)
}

fn render_thumbs(
    mut commands: Commands,
    mut thumbs: ResMut<Thumbnails>,
    models: Option<Res<BikeModels>>,
    meshes: Option<ResMut<Assets<Mesh>>>,
    materials: Option<ResMut<Assets<GearMaterial>>>,
    gl: Option<Res<crate::webgl::OnWebGl>>,
) {
    // Without a renderer (headless tests) nothing is drawn.
    let (Some(mut meshes), Some(mut materials)) = (meshes, materials) else {
        return;
    };
    let thumbs = &mut *thumbs;
    thumbs.on_gl = gl.is_some_and(|g| g.0);
    // Keep an app's phone budget even with WebGPU (4T).
    if thumbs.on_gl {
        thumbs.cache.set_cap(CACHE_SIZE_GL);
    }
    let setup = thumb_setup(thumbs.on_gl);
    for key in thumbs.cache.frame(crate::switches::pipelines_pending() > 0) {
        if let Some((ents, _)) = thumbs.jobs.remove(&key) {
            for e in ents {
                if let Ok(mut c) = commands.get_entity(e) {
                    c.despawn();
                }
            }
        }
    }
    // One more a frame: its meshes are made and uploaded in it.
    let now = (thumbs.cache.rendering() + 1).min(setup.at_once);
    let started = thumbs.cache.start(now);
    if started.is_empty() {
        return;
    }
    for (key, image) in started {
        let used: Vec<usize> = thumbs.jobs.values().map(|(_, s)| *s).collect();
        let k = (0..AT_ONCE * 2).find(|s| !used.contains(s)).unwrap_or(0);
        let at = spot(k);
        let (eye, target, stage, subjects) = match &key {
            ThumbKey::Part(part) => {
                let models = models.as_deref().cloned().unwrap_or_default();
                let shot = thumb_shots::part_picture(part, &models);
                let ents = (shot.shown.iter())
                    .map(|s| {
                        spawn_bike(
                            &mut commands,
                            &s.model,
                            part.paint,
                            s.at.with_translation(at + s.at.translation),
                            &mut meshes,
                            &mut materials,
                            &mut thumbs.materials,
                        )
                    })
                    .collect();
                (shot.eye, shot.target, shot.stage, ents)
            }
            ThumbKey::Rider(r) => {
                let c = r.look.character.validated();
                let scale = c.scale();
                // Standing at ease, as at the mirror (never animated).
                let pose = ocw_assets::pose::idle_aged(
                    &ocw_assets::shipped::rider_rig(),
                    0.0,
                    c.age.idle_hunch(),
                );
                let Thumbnails {
                    rider_meshes,
                    materials: mat_cache,
                    ..
                } = &mut *thumbs;
                let (root, _) = crate::workshop::spawn_rider_model(
                    &mut commands,
                    &r.look,
                    "",
                    &r.kit,
                    layer(),
                    scale,
                    Some(&pose),
                    // The glasses' pictures show the self-tinting lens
                    // clear and dark at once (4C).
                    if r.shot == RiderShot::Glasses {
                        crate::gear::LensTint::Halves
                    } else {
                        crate::gear::LensTint::Level(crate::workshop::ROOM_TINT)
                    },
                    &mut meshes,
                    rider_meshes,
                    &mut materials,
                    mat_cache,
                );
                commands.entity(root).insert(Transform::from_translation(
                    at + standing_root(&c).translation,
                ));
                let (eye, target) = rider_framing(&c, r.shot);
                let stage = match r.shot {
                    RiderShot::FaceFront | RiderShot::Figure => PORTRAIT,
                    _ => RIDER,
                };
                (eye, target, stage, vec![root])
            }
        };
        let mut ents: Vec<Entity> = subjects;
        // Two lamps of its own (a directional light is one for all, and
        // WebGL 2 draws a single one, the ride's sun).
        let far = eye.distance(target);
        for (from, lux) in thumb_shots::lights(eye, target)
            .into_iter()
            .zip([stage.key, stage.edge])
        {
            let d = far * 1.3;
            ents.push(
                commands
                    .spawn((
                        PointLight {
                            // (Bevy's lumens of a lamp that shines all round.)
                            intensity: lux * 4.0 * std::f32::consts::PI * d * d,
                            range: 12.0,
                            shadow_maps_enabled: false,
                            ..default()
                        },
                        Transform::from_translation(at + target + from * d),
                        layer(),
                    ))
                    .id(),
            );
        }
        let camera = commands
            .spawn((
                Camera3d::default(),
                Camera {
                    order: -20 - k as isize,
                    clear_color: ClearColorConfig::Custom(stage.ground),
                    ..default()
                },
                RenderTarget::Image(image.into()),
                Projection::Perspective(PerspectiveProjection {
                    fov: FOV_Y,
                    near: 0.02,
                    // (Not the next picture's subject.)
                    far: 20.0,
                    ..default()
                }),
                Transform::from_translation(at + eye).looking_at(at + target, Vec3::Y),
                AmbientLight {
                    color: Color::WHITE,
                    brightness: stage.ambient,
                    ..default()
                },
                setup.msaa,
                bevy::camera::Exposure { ev100: 7.5 },
                layer(),
            ))
            .id();
        if let Some(clusters) = crate::workshop::scene_clusters(thumbs.on_gl) {
            commands.entity(camera).insert(clusters);
        }
        ents.push(camera);
        thumbs.jobs.insert(key, (ents, k));
    }
}

/// The near level of `model` at `at`, on the thumbnails' layer.
fn spawn_bike(
    commands: &mut Commands,
    model: &ocw_assets::model::Model,
    paint: Rgb,
    at: Transform,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<GearMaterial>,
    cache: &mut HashMap<Vec<u32>, Handle<GearMaterial>>,
) -> Entity {
    let handles = crate::workshop::upload(model, meshes, false);
    let colours = crate::workshop::bike_colours(paint);
    let root = commands.spawn((at, Visibility::default(), layer())).id();
    let far = model.node(ocw_assets::pose::bike_nodes::LOD1);
    let mut ents: Vec<Entity> = Vec::new();
    for (n, node) in model.nodes.iter().enumerate() {
        let parent = node.parent.map_or(root, |p| ents[p]);
        let e = commands
            .spawn((
                Transform {
                    translation: node.translation,
                    rotation: node.rotation,
                    scale: node.scale,
                },
                if far.is_some_and(|f| model.is_below(n, f)) {
                    Visibility::Hidden
                } else {
                    Visibility::Inherited
                },
                ChildOf(parent),
                layer(),
            ))
            .id();
        for (mesh, mat) in &handles[n] {
            let m = &model.materials[*mat];
            let material = crate::workshop::part_material(
                cache, materials, &m.name, &node.name, m.color, &colours,
            );
            commands.spawn((
                Mesh3d(mesh.clone()),
                MeshMaterial3d(material),
                ChildOf(e),
                layer(),
            ));
        }
        ents.push(e);
    }
    root
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression (the user's iPhone, 2026-12-02: selecting a part of the
    /// body in the dressing room closed the page): on WebGL 2 the tiles'
    /// thumbnails render into the canvas's format (RGBA – BGRA failed to
    /// upload, "INVALID_ENUM: texSubImage2D: invalid format", and needs
    /// pipelines of its own, as the ride photo that closed the page in
    /// v6.89), without MSAA and two at a time; the desktop as before.
    #[test]
    fn a_phone_keeps_fewer_thumbnails() {
        // Spec 4C *The phone's memory budget*: 48 kept on WebGL 2.
        let mut c: ThumbCache<u32> = ThumbCache::new(CACHE_SIZE);
        let parts: Vec<ThumbKey> = (0..100u32).map(|i| key("stock", i)).collect();
        for (i, k) in parts.iter().enumerate() {
            c.request(k, || i as u32);
        }
        assert_eq!(c.len(), 100);
        c.set_cap(CACHE_SIZE_GL);
        assert_eq!(c.len(), CACHE_SIZE_GL);
        assert!(c.state(&parts[99]).is_some(), "the newest stay");
        assert!(c.state(&parts[0]).is_none(), "the oldest go");
        const {
            assert!(
                CACHE_SIZE_GL * (THUMB_SIZE.x * THUMB_SIZE.y) as usize * 4 < 8 << 20,
                "under 8 MB"
            )
        };
    }

    /// The workshop applies its phone budget before the renderer starts.
    /// WebGPU on a phone must keep it too.
    #[test]
    fn webgpu_keeps_the_phone_limit_when_the_renderer_starts() {
        let mut app = App::new();
        app.init_resource::<Thumbnails>()
            .insert_resource(Assets::<Mesh>::default())
            .insert_resource(Assets::<GearMaterial>::default())
            .add_systems(Update, render_thumbs);
        let mut t = app.world_mut().resource_mut::<Thumbnails>();
        t.cache.set_cap(CACHE_SIZE_GL);
        app.update();
        let t = app.world().resource::<Thumbnails>();
        assert!(!t.on_gl);
        assert_eq!(t.cache.capacity(), 48);
    }

    #[test]
    fn thumbnails_on_webgl2_use_the_canvas_format() {
        let gl = thumb_setup(true);
        assert_eq!(gl.format, TextureFormat::Rgba8UnormSrgb);
        assert_eq!(gl.msaa, bevy::render::view::Msaa::Off);
        assert!(gl.at_once <= 2);
        let desk = thumb_setup(false);
        assert_eq!(desk.format, TextureFormat::Bgra8UnormSrgb);
        assert_eq!(desk.at_once, AT_ONCE);
        assert_eq!(
            crate::webgl::target_format(true),
            TextureFormat::Rgba8UnormSrgb
        );
        // The image a tile asks for has that format.
        let mut t = Thumbnails {
            on_gl: true,
            ..Default::default()
        };
        let mut images = Assets::<Image>::default();
        let h = t.image(&key("a", 1), &mut images);
        assert_eq!(
            images.get(&h).unwrap().texture_descriptor.format,
            TextureFormat::Rgba8UnormSrgb
        );
    }

    fn key(model: &str, paint: u32) -> ThumbKey {
        ThumbKey::Part(PartThumb {
            profile: ProfileId::Road,
            slot: "wheels".into(),
            model: model.into(),
            paint: Rgb(paint),
        })
    }

    fn rider(look: RiderLook, shot: RiderShot) -> ThumbKey {
        ThumbKey::Rider(RiderThumb {
            look,
            kit: vec!["helmet-road".into()],
            shot,
        })
    }

    #[test]
    fn portraits_enlarge_the_centre_without_stretching_it() {
        for shot in [RiderShot::FaceFront, RiderShot::Figure] {
            let key = rider(RiderLook::default(), shot);
            let area = key.crop().unwrap();
            let size = THUMB_SIZE.as_vec2();
            assert_eq!(area.center(), 0.5 * size);
            assert_eq!(area.height(), size.y);
            assert!((0.6 * size.x..0.8 * size.x).contains(&area.width()));
            assert_eq!(key.card_aspect(), area.width() / area.height());
        }
        let other = rider(RiderLook::default(), RiderShot::Helmet);
        assert!(other.crop().is_none());
        assert_eq!(other.card_aspect(), THUMB_ASPECT);
    }

    #[test]
    fn braid_and_bun_previews_face_away() {
        for (i, style) in ocw_core::character::HAIR_STYLES.iter().enumerate() {
            let back = matches!(
                *style,
                "Ponytail"
                    | "Bun"
                    | "Low ponytail"
                    | "Single braid"
                    | "Two braids"
                    | "Low bun"
                    | "Locs tied back"
                    | "Cornrows"
                    | "French braid"
                    | "Boxer braids"
                    | "Messy bun"
                    | "Braided bun"
                    | "Half-up"
            );
            let shot = if back {
                RiderShot::HairBack
            } else {
                RiderShot::Hair
            };
            assert_eq!(RiderShot::of_hair(i as u8), shot, "{style}");
        }
    }

    /// The character tiles' pictures (spec §14 Phase 4, 4N): keyed by the
    /// whole look, the kit and the shot – another hair style, beard,
    /// shape, age, skin or colour is another picture, the same look again
    /// the same one, rendered once; part and rider pictures never mix.
    #[test]
    fn a_character_picture_is_keyed_by_the_look_and_rendered_once() {
        use ocw_core::Character;
        let mut c: ThumbCache<u32> = ThumbCache::new(64);
        let mut next = 0u32;
        let mut make = || {
            next += 1;
            next
        };
        let base = RiderLook::default();
        let with = |f: &dyn Fn(&mut Character)| {
            let mut l = base;
            f(&mut l.character);
            l
        };
        let looks = [
            base,
            with(&|ch| ch.hair = 7),
            with(&|ch| ch.beard = 4),
            with(&|ch| ch.moustache = 2),
            with(&|ch| ch.shape = ocw_core::BodyShape::Ample),
            with(&|ch| ch.base = ocw_core::BaseBody::B),
            with(&|ch| ch.age = ocw_core::character::Age::Sixties),
            with(&|ch| ch.glasses = 2),
            with(&|ch| ch.hair_colour = Rgb(0xD8B27A)),
        ];
        let imgs: Vec<u32> = looks
            .iter()
            .map(|l| c.request(&rider(*l, RiderShot::Face), &mut make))
            .collect();
        let mut uniq = imgs.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), looks.len(), "one picture per look");
        // The same look again: the same picture, no new render.
        assert_eq!(
            c.request(&rider(looks[1], RiderShot::Face), &mut make),
            imgs[1]
        );
        // Another shot or another helmet: another picture.
        assert_ne!(c.request(&rider(base, RiderShot::Body), &mut make), imgs[0]);
        let bare = ThumbKey::Rider(RiderThumb {
            look: base,
            kit: Vec::new(),
            shot: RiderShot::Face,
        });
        assert_ne!(c.request(&bare, &mut make), imgs[0]);
        assert_ne!(c.request(&key("stock", 0), &mut make), imgs[0]);
        while !c.start(AT_ONCE).is_empty() {
            for _ in 0..FRAMES_PER_THUMB {
                c.frame(false);
            }
        }
        assert_eq!(c.renders, looks.len() + 3);
    }

    /// Regression (2026-11-17, the hair tiles showed a small head low in
    /// the picture): every shot holds what it is of – for short, tall and
    /// hunched riders of any age –, large in the picture.
    #[test]
    fn a_character_picture_frames_its_shot() {
        use ocw_core::character::Age;
        for height in [0u8, 1, 2] {
            for age in Age::ALL {
                let mut c = ocw_core::Character {
                    age,
                    hair: 2, // Long
                    ..Default::default()
                };
                c.height_cm = [160, 178, 196][usize::from(height)];
                let c = c.validated();
                let k = c.scale();
                let head = head_centre(k, c.age.idle_hunch());
                let up = |y: f32| Vec3::Y * y * k;
                for hair in [0, 1, 7] {
                    let short = ocw_core::Character { hair, ..c };
                    let (eye, target) = rider_framing(&short, RiderShot::Hair);
                    let of = |p| crate::thumb_shots::in_picture(eye, target, p).0.y;
                    let (low, high) = (of(head - up(0.10)), of(head + up(0.12)));
                    assert!(low > -1.0 && high < 1.0 && (high - low) * 0.5 > 0.65);
                }
                for shot in RiderShot::ALL {
                    // From where to where in the picture's height, and the
                    // least share of it that is.
                    let (low, high, share) = match shot {
                        RiderShot::Face | RiderShot::FaceFront => {
                            (head - up(HEAD_HALF), head + up(HEAD_HALF), 0.6)
                        }
                        RiderShot::Glasses => (head - up(0.03), head + up(0.04), 0.4),
                        RiderShot::Helmet => (head - up(0.09), head + up(0.15), 0.6),
                        RiderShot::Hair | RiderShot::HairBack => {
                            (head - up(0.2), head + up(0.12), 0.6)
                        }
                        RiderShot::Beard => (head - up(0.12), head, 0.5),
                        RiderShot::Body => (up(0.7), up(1.78), 0.7),
                        RiderShot::Figure => (up(0.84), up(1.51), 0.8),
                        RiderShot::Torso => (up(0.75), up(1.45), 0.6),
                        RiderShot::Chest => (up(1.0), up(1.45), 0.6),
                        RiderShot::Hands => (hand(&c) - up(0.07), hand(&c) + up(0.07), 0.5),
                        RiderShot::Legs => (up(0.35), up(1.0), 0.6),
                        RiderShot::Socks => (up(0.02), up(0.38), 0.6),
                        RiderShot::Feet => (up(0.01), up(0.14), 0.3),
                    };
                    let (eye, target) = rider_framing(&c, shot);
                    let of = |p| crate::thumb_shots::in_picture(eye, target, p).0;
                    let (low, high) = (of(low), of(high));
                    let what = format!("{shot:?} {} {age:?}: {low} {high}", c.height_cm);
                    assert!(low.y > -1.0 && high.y < 1.0, "{what}");
                    assert!((high.y - low.y) * 0.5 > share, "{what}");
                    assert!(low.x.abs().max(high.x.abs()) < 0.5, "{what}");
                    let ahead = (eye - target).z < 0.0;
                    assert_eq!(ahead, shot != RiderShot::HairBack, "{what}");
                }
            }
        }
        let style = |n: &str| {
            let all = ocw_core::character::HAIR_STYLES;
            RiderShot::of_hair(all.iter().position(|s| *s == n).unwrap() as u8)
        };
        for tied in ["Bun", "Ponytail", "Two braids", "Locs tied back"] {
            assert_eq!(style(tied), RiderShot::HairBack);
        }
        assert_eq!(style("Short"), RiderShot::Hair);
    }

    /// Render once, reuse: a second request of the same part and paint
    /// gets the same image and no new render; another paint or part is
    /// its own thumbnail.
    /// Regression (the pictures of the simple workshop, 2026-12-29: whole
    /// lines of small pictures empty, still after 90 s): a render waits for
    /// the pipelines it is drawn with, at most [`MAX_HELD_FRAMES`].
    #[test]
    fn a_thumbnail_waits_for_the_graphics_card() {
        let mut c: ThumbCache<u32> = ThumbCache::default();
        let k = key("stock", 1);
        c.request(&k, || 1);
        c.start(AT_ONCE);
        for _ in 0..FRAMES_PER_THUMB * 5 {
            assert!(c.frame(true).is_empty(), "closed while compiling");
        }
        for _ in 0..SETTLED_FRAMES - 1 {
            assert!(c.frame(false).is_empty());
        }
        assert_eq!(c.frame(false), vec![k.clone()]);
        assert_eq!(c.state(&k), Some(ThumbState::Done));
        // Something that always compiles does not keep the camera for ever.
        let k = key("stock", 2);
        c.request(&k, || 2);
        c.start(AT_ONCE);
        let n = (0..2 * MAX_HELD_FRAMES).take_while(|_| c.frame(true).is_empty());
        assert_eq!(n.count() as u32 + 1, FRAMES_PER_THUMB + MAX_HELD_FRAMES);
    }

    #[test]
    fn the_next_face_can_finish_sooner_but_still_waits_for_new_pipelines() {
        let mut c = ThumbCache::new(8);
        let mut look = RiderLook::default();
        let a = rider(look, RiderShot::FaceFront);
        c.request(&a, || 1);
        c.start(AT_ONCE_GL);
        for _ in 1..FRAMES_PER_THUMB {
            assert!(c.frame(false).is_empty());
        }
        assert_eq!(c.frame(false), vec![a]);

        look.character.hair = 2;
        let b = rider(look, RiderShot::FaceFront);
        let body = rider(look, RiderShot::Figure);
        c.request(&b, || 2);
        c.request(&body, || 3);
        c.start(AT_ONCE_GL);
        // The new portrait has to show up before the first full figure.
        for _ in 0..FRAMES_PER_THUMB - 1 {
            c.frame(false);
        }
        assert!(c.ready(&b));
        assert!(!c.ready(&body));
        assert_eq!(c.frame(false), vec![body]);

        look.character.hair = 4;
        let d = rider(look, RiderShot::FaceFront);
        c.request(&d, || 4);
        c.start(AT_ONCE_GL);
        for _ in 0..4 {
            assert!(c.frame(false).is_empty());
        }
        assert!(c.frame(true).is_empty());
        for _ in 1..SETTLED_FRAMES {
            assert!(c.frame(false).is_empty());
        }
        assert_eq!(c.frame(false), vec![d]);
    }

    #[test]
    fn a_thumbnail_is_rendered_once_and_reused() {
        let mut c: ThumbCache<u32> = ThumbCache::new(16);
        let mut next = 0u32;
        let mut make = || {
            next += 1;
            next
        };
        let a = c.request(&key("wheel-carbon-50", 0xff0000), &mut make);
        assert_eq!(
            c.state(&key("wheel-carbon-50", 0xff0000)),
            Some(ThumbState::Queued)
        );
        assert_eq!(c.start(AT_ONCE).len(), 1);
        assert_eq!(c.renders, 1);
        for _ in 0..FRAMES_PER_THUMB - 1 {
            assert!(c.frame(false).is_empty());
        }
        assert_eq!(c.frame(false), vec![key("wheel-carbon-50", 0xff0000)]);
        assert_eq!(
            c.state(&key("wheel-carbon-50", 0xff0000)),
            Some(ThumbState::Done)
        );
        // Again: the same image, nothing to render.
        assert_eq!(c.request(&key("wheel-carbon-50", 0xff0000), &mut make), a);
        assert!(c.start(AT_ONCE).is_empty());
        assert_eq!(c.renders, 1);
        // Keyed by part and paint.
        let b = c.request(&key("wheel-carbon-50", 0x00ff00), &mut make);
        let d = c.request(&key("wheel-carbon-45", 0xff0000), &mut make);
        assert!(a != b && b != d && a != d);
        assert_eq!(c.start(AT_ONCE).len(), 2);
        assert_eq!(c.renders, 3);
        assert_eq!(c.len(), 3);
    }

    /// At most `AT_ONCE` cameras; the rest wait their turn, the newest
    /// request first.
    #[test]
    fn renders_wait_their_turn() {
        let mut c: ThumbCache<usize> = ThumbCache::new(64);
        let n = 2 * AT_ONCE + 2;
        for i in 0..n {
            c.request(&key(&format!("m{i}"), 1), || i);
        }
        let first = c.start(AT_ONCE);
        assert_eq!(first.len(), AT_ONCE);
        assert_eq!(first[0].0, key(&format!("m{}", n - 1), 1));
        assert!(c.start(AT_ONCE).is_empty());
        for _ in 0..FRAMES_PER_THUMB {
            c.frame(false);
        }
        assert_eq!(c.rendering(), 0);
        assert_eq!(c.start(AT_ONCE).len(), AT_ONCE);
        for _ in 0..FRAMES_PER_THUMB {
            c.frame(false);
        }
        assert_eq!(c.start(AT_ONCE).len(), 2);
        assert_eq!(c.renders, n);
    }

    /// Beyond the cap the least recently used thumbnail goes (a used one
    /// stays), never one being rendered.
    #[test]
    fn the_least_recently_used_go_first() {
        let mut c: ThumbCache<usize> = ThumbCache::new(3);
        c.request(&key("a", 1), || 1);
        c.request(&key("b", 1), || 2);
        c.request(&key("c", 1), || 3);
        c.start(1); // "c" renders
        c.request(&key("a", 1), || 99); // "a" used again
        c.request(&key("d", 1), || 4);
        assert_eq!(c.len(), 3);
        assert_eq!(c.state(&key("b", 1)), None);
        assert!(c.state(&key("a", 1)).is_some());
        assert!(matches!(
            c.state(&key("c", 1)),
            Some(ThumbState::Rendering(_))
        ));
        // An evicted key is rendered again when it comes back.
        c.request(&key("b", 1), || 5);
        assert_eq!(c.state(&key("b", 1)), Some(ThumbState::Queued));
    }

    /// A place in a page shows a loading mark until the picture is there,
    /// and then the picture – at once if it was made
    /// before; what is not in sight is not made (the user's phone,
    /// 2026-12-29: black squares while paging).
    #[test]
    fn a_picture_comes_up_when_it_is_there_and_in_sight() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Thumbnails>()
            .init_resource::<ThumbDump>()
            .insert_resource(Assets::<Image>::default())
            .add_systems(Update, show_pictures);
        let put = |app: &mut App, model: &str, y: f32| {
            let key = key(model, 1);
            let parts = app.world_mut().resource_scope(|w, mut t: Mut<Thumbnails>| {
                t.picture(&key, &mut w.resource_mut::<Assets<Image>>())
            });
            let mut size = ComputedNode::DEFAULT;
            size.size = Vec2::new(90.0, 60.0);
            let at = Vec2::new(100.0, y);
            app.world_mut()
                .spawn((
                    parts,
                    size,
                    UiGlobalTransform::from_translation(at),
                    bevy::ui::CalculatedClip::default().with_rect(
                        Rect::new(0.0, 0.0, 400.0, 300.0),
                        &UiGlobalTransform::default(),
                    ),
                    InheritedVisibility::VISIBLE,
                ))
                .id()
        };
        let alpha = |app: &App, e| app.world().get::<ImageNode>(e).unwrap().color.alpha();
        let loading = |app: &App, e| {
            let w = app.world();
            let mark = w.get::<Children>(e).expect("a loading mark")[0];
            assert_eq!(w.get::<Children>(mark).unwrap().len(), 3);
            w.get::<Visibility>(mark) != Some(&Visibility::Hidden)
        };
        let a = put(&mut app, "a", 100.0);
        let far = put(&mut app, "far", 700.0);
        let grounds = app.world().get::<BackgroundColor>(a).unwrap().0;
        assert_eq!(grounds, ground(&key("a", 1)));
        app.update();
        let state =
            |app: &App, m: &str| app.world().resource::<Thumbnails>().cache.state(&key(m, 1));
        assert_eq!(state(&app, "a"), Some(ThumbState::Queued));
        assert_eq!(state(&app, "far"), None, "below the page's edge");
        let make = |app: &mut App| {
            let mut t = app.world_mut().resource_mut::<Thumbnails>();
            t.cache.start(AT_ONCE);
            (0..FRAMES_PER_THUMB).for_each(|_| drop(t.cache.frame(false)));
        };
        app.update();
        assert_eq!(alpha(&app, a), 0.0, "do not show the blank render target");
        assert!(loading(&app, a));
        make(&mut app);
        for _ in 0..200 {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(alpha(&app, a), 1.0);
        assert!(!loading(&app, a));
        assert_eq!(alpha(&app, far), 0.0);
        // Leafing on and back: whole from its first frame.
        app.world_mut().entity_mut(a).despawn();
        let again = put(&mut app, "a", 100.0);
        assert_eq!(alpha(&app, again), 1.0);
        assert!(!loading(&app, again));
        // Scrolling past cannot pin an extra image outside the cache.
        let image = |app: &App| app.world().get::<ImageNode>(again).unwrap().image.id();
        let id = image(&app);
        app.world_mut()
            .entity_mut(again)
            .insert(InheritedVisibility::HIDDEN);
        app.update();
        assert_ne!(image(&app), id);
        app.world_mut()
            .entity_mut(again)
            .insert(InheritedVisibility::VISIBLE);
        app.update();
        assert_eq!(image(&app), id);
        assert_eq!(alpha(&app, again), 1.0, "back in view immediately");
        // Leafed past while it waits: not made.
        let b = put(&mut app, "b", 100.0);
        app.update();
        assert_eq!(state(&app, "b"), Some(ThumbState::Queued));
        app.world_mut().entity_mut(b).despawn();
        app.update();
        assert_eq!(state(&app, "b"), None);
        assert_eq!(app.world().resource::<Thumbnails>().cache.renders, 1);
    }

    /// Regression (2026-11-17, "the stand's tiles show only the upper part
    /// of the thumbnail"): the picture a tile draws has the aspect of the
    /// image it is rendered into – the workshop's pages and the menu's grid.
    #[test]
    fn tiles_draw_the_whole_thumbnail() {
        let mut images = Assets::<Image>::default();
        let mut thumbs = Thumbnails::default();
        for k in [
            key("stock", 1),
            rider(RiderLook::default(), RiderShot::Face),
        ] {
            let h = thumbs.image(&k, &mut images);
            let s = images.get(&h).expect("the thumbnail's image").size();
            assert_eq!(s, THUMB_SIZE);
            let (w, h) = crate::menu::thumb_picture_vh(THUMB_ASPECT);
            assert!((w / h - THUMB_ASPECT).abs() < 1e-4);
        }
    }
}
