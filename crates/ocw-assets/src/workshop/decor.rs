//! The workshop's and the dressing room's decoration (spec 14 Phase 4,
//! 4P W-P2 – W-P7): the wall slots, the keep-out volumes, a pure plan
//! ([`decor_plan`]: the room's layout, the rider's seed, what was earned,
//! the wall's photos → the items) and the merged meshes ([`decor_model`]:
//! a few primitives, one per material) with the atlas cells of the
//! posters and the photos.
//!
//! **Individual for every rider:** the start set of 3 posters, their
//! colours and compositions, the slots' order, the photos' tilts and
//! overlaps come from the **seed** (the hash of the account id, or of the
//! local rider's id: the same room on every device); the souvenir and
//! advert posters, pennants, medals, trophies, the stats board and the
//! map from what was **earned** (the ride history, the garage – derived
//! each time, never stored: Q38); the photo wall from the rider's **own
//! photographer photos** (Q39: picked automatically, hung like a pin
//! board, tilted about ±12°, some overlapping by at most a third, held by
//! pins, tape and clips, the newest on top; posters stay straight).
//!
//! **Nothing covers what the rider works on** ([`keep_out`], enforced by
//! the tests): decoration hangs flat on the walls (≤ [`MAX_WALL_DEPTH`]
//! deep) or stands on the floor along the walls, never in the box around
//! the stand's bike, the rider's column at the mirror and the space to the
//! mirror and the dressing room's cameras, the mirror's glass, in front of
//! the hooks' bikes and cards, or near a camera's eye. Decorations take no
//! clicks or taps (the renderer gives them no picking).

use std::f32::consts::{PI, TAU};

use glam::{Quat, Vec2, Vec3};

use super::{BACK_WALL_Z, CEILING_Y, FRONT_Z, Layout};
use crate::mesh::Shape;
use crate::model::{Material, Model, Node, Primitive};
use crate::posters::{PosterSpec, Product, Rng, Template};

/// The deepest a wall item may stand out from its wall (m).
pub const MAX_WALL_DEPTH: f32 = 0.06;
/// Photos on the wall: computers, phones (Q39 (i)).
pub const PHOTOS_DESKTOP: usize = 15;
pub const PHOTOS_PHONE: usize = 9;
/// The photos' seeded tilt, at most (rad; Q39: about ±12°).
pub const MAX_TILT: f32 = 12.0 * PI / 180.0;
/// A photo covers at most this share of one under it (Q39: a third).
pub const MAX_COVER: f32 = 1.0 / 3.0;
/// The start set (Q38).
pub const START_POSTERS: usize = 3;
/// Medal thresholds: distance (km) and climbing (m).
pub const KM_MEDALS: [f64; 4] = [100.0, 1_000.0, 5_000.0, 10_000.0];
pub const CLIMB_MEDALS: [f64; 2] = [10_000.0, 50_000.0];
/// Budgets (spec 4P *Performance*): triangles and draw calls of all
/// decoration.
pub const MAX_TRIANGLES: usize = 15_000;
pub const MAX_DRAWS: usize = 10;

/// A wall of the room.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wall {
    /// The hook wall (z = [`BACK_WALL_Z`]).
    Back,
    /// The workshop side (x = −half).
    Left,
    /// The dressing room (x = +half).
    Right,
    /// The front wall (z = [`FRONT_Z`], 4P W-P1).
    Front,
}

impl Wall {
    /// The normal into the room.
    pub fn normal(self) -> Vec3 {
        match self {
            Wall::Back => Vec3::Z,
            Wall::Front => Vec3::NEG_Z,
            Wall::Left => Vec3::X,
            Wall::Right => Vec3::NEG_X,
        }
    }

    /// Rightwards along the wall as seen facing it from inside.
    pub fn across(self) -> Vec3 {
        (-self.normal()).cross(Vec3::Y)
    }
}

/// What an item is.
#[derive(Debug, Clone, PartialEq)]
pub enum ItemKind {
    /// A poster (straight; its atlas cell).
    Poster {
        cell: Cell,
        spec: PosterSpec,
    },
    /// A photo of the wall (`index` into the input's photos), its
    /// fastener.
    Photo {
        cell: Cell,
        index: usize,
        fastener: Fastener,
    },
    /// The cork board behind the photos.
    PinBoard,
    /// "NAME's workshop" over the side door.
    Sign {
        cell: Cell,
    },
    /// The "newk it" banner over the hooks (the plain poster-atlas banner;
    /// the wall now carries the traced [`ItemKind::Logo`]s instead).
    Banner {
        cell: Cell,
    },
    /// A logo of the back wall above the hooks (the logo atlas): the
    /// "newk it" logo and, directly under it, AUMER*92 SERVICE*COURSE.
    Logo {
        cell: Cell,
    },
    /// A pennant of a world ridden (on a string).
    Pennant {
        cell: Cell,
    },
    /// The pennants' string.
    String,
    /// The wall clock above the pegboard (the hands at `minutes` of the
    /// day).
    Clock {
        minutes: u32,
    },
    /// The stats board (a whiteboard; its cell).
    StatsBoard {
        cell: Cell,
    },
    /// The map of places ridden (its cell).
    Map {
        cell: Cell,
    },
    /// The rider card on the locker's door.
    RiderCard {
        cell: Cell,
    },
    /// A sticker on the locker (a brand's).
    Sticker {
        cell: Cell,
    },
    /// A jersey of the rider's own on the rail.
    Jersey {
        look: JerseyLook,
    },
    /// The jersey rail.
    Rail,
    /// The medal rack and a medal.
    MedalRack,
    Medal {
        kind: Medal,
    },
    /// The trophy shelf and a trophy.
    TrophyShelf,
    Trophy {
        size: f32,
    },
    /// The framed newk it kit.
    FramedKit,
    /// The picture lights over the photo wall (emissive strips).
    PictureLight,
    /// Floor things: a mat, a plant in a pot, a parts bin, an oil spot.
    Mat,
    Plant,
    Bin,
    OilSpot,
}

/// How a photo is held (Q39).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fastener {
    Pin,
    Tape,
    Clip,
}

/// The medals (spec 4P *Individual*: distance 100 / 1,000 / 5,000 /
/// 10,000 km; climbing 10,000 / 50,000 m; rides in every world).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Medal {
    Km(u32),
    Climb(u32),
    EveryWorld,
}

/// A jersey's look on the rail (the caller maps the owned kit).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JerseyLook {
    /// sRGB colours: the body and the trim (the design's band).
    pub body: u32,
    pub trim: u32,
    /// The design's second colour (sleeves; the newk it kit's blue).
    pub second: u32,
}

/// One decoration item: where it is and what it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub kind: ItemKind,
    /// The wall it hangs on (`None`: on the floor or a shelf).
    pub wall: Option<Wall>,
    /// Its centre: on the wall's face (the item stands out by `depth`
    /// along the wall's normal), or the floor point of a floor item.
    pub centre: Vec3,
    /// Its size in the wall's plane (across, up); a floor item's width
    /// (x) and depth (z).
    pub size: Vec2,
    pub depth: f32,
    /// Turned about the wall's normal (rad; photos only).
    pub tilt: f32,
    /// Stacking order on the wall (photos: the newest highest).
    pub layer: u32,
    /// A floor item's height.
    pub height: f32,
}

impl Item {
    fn on_wall(kind: ItemKind, wall: Wall, centre: Vec3, size: Vec2, depth: f32) -> Self {
        Self {
            kind,
            wall: Some(wall),
            centre,
            size,
            depth,
            tilt: 0.0,
            layer: 0,
            height: 0.0,
        }
    }

    fn on_floor(kind: ItemKind, at: Vec3, size: Vec2, height: f32) -> Self {
        Self {
            kind,
            wall: None,
            centre: at,
            size,
            depth: 0.0,
            tilt: 0.0,
            layer: 0,
            height,
        }
    }

    /// The item's box: centre, half extents along its axes, its axes
    /// (across, up, out of the wall; a floor item: x, y, z).
    pub fn obb(&self) -> (Vec3, Vec3, [Vec3; 3]) {
        match self.wall {
            Some(w) => {
                let n = w.normal();
                let rot = Quat::from_axis_angle(n, self.tilt);
                let a = rot * w.across();
                let u = rot * Vec3::Y;
                let d = self.depth.max(0.002);
                (
                    self.centre + n * d * 0.5,
                    Vec3::new(self.size.x * 0.5, self.size.y * 0.5, d * 0.5),
                    [a, u, n],
                )
            }
            None => (
                self.centre + Vec3::Y * self.height * 0.5,
                Vec3::new(self.size.x * 0.5, self.height * 0.5, self.size.y * 0.5),
                [Vec3::X, Vec3::Y, Vec3::Z],
            ),
        }
    }

    /// The axis-aligned bounds of [`Item::obb`].
    pub fn aabb(&self) -> (Vec3, Vec3) {
        let (c, h, ax) = self.obb();
        let e = ax[0].abs() * h.x + ax[1].abs() * h.y + ax[2].abs() * h.z;
        (c - e, c + e)
    }

    /// Whether the segment `a` – `b` passes through the item's box.
    pub fn hits_segment(&self, a: Vec3, b: Vec3) -> bool {
        let (c, h, ax) = self.obb();
        let (o, d) = (a - c, b - a);
        let (mut t0, mut t1) = (0.0f32, 1.0f32);
        for k in 0..3 {
            let (oo, dd, hh) = (o.dot(ax[k]), d.dot(ax[k]), h[k]);
            if dd.abs() < 1e-9 {
                if oo.abs() > hh {
                    return false;
                }
                continue;
            }
            let (mut ta, mut tb) = ((-hh - oo) / dd, (hh - oo) / dd);
            if ta > tb {
                std::mem::swap(&mut ta, &mut tb);
            }
            t0 = t0.max(ta);
            t1 = t1.min(tb);
            if t0 > t1 {
                return false;
            }
        }
        true
    }

    /// The four corners of a wall item's face (bottom left, bottom
    /// right, top right, top left as seen from the room), `lift` out
    /// from the wall.
    pub fn corners(&self, lift: f32) -> [Vec3; 4] {
        let w = self.wall.unwrap_or(Wall::Back);
        let n = w.normal();
        let rot = Quat::from_axis_angle(n, self.tilt);
        let a = rot * w.across() * self.size.x * 0.5;
        let u = rot * Vec3::Y * self.size.y * 0.5;
        let c = self.centre + n * lift;
        [c - a - u, c + a - u, c + a + u, c - a + u]
    }
}

/// A cell of an atlas, in fractions of its size (x, y, w, h; y down).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell {
    pub atlas: Atlas,
    pub rect: [f32; 4],
}

/// The two atlases (spec 4P *Performance*): posters and signs, photos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Atlas {
    Posters,
    Photos,
    /// The logos' own atlas ([`LOGO_ATLAS_ASPECT`]: 16 : 9, two cells
    /// of 16 : 4.5 one above the other).
    Logos,
}

/// The logo atlas's height over its width.
pub const LOGO_ATLAS_ASPECT: f32 = 9.0 / 16.0;

impl Cell {
    /// The cell in pixels of an atlas `size` wide (x, y, w, h); the logo
    /// atlas is `size` × 9 / 16 high.
    pub fn pixels(&self, size: u32) -> (u32, u32, u32, u32) {
        let s = size as f32;
        let sy = if self.atlas == Atlas::Logos {
            self.logo_height(size) as f32
        } else {
            s
        };
        let x = (self.rect[0] * s).round() as u32;
        let y = (self.rect[1] * sy).round() as u32;
        let x1 = ((self.rect[0] + self.rect[2]) * s).round() as u32;
        let y1 = ((self.rect[1] + self.rect[3]) * sy).round() as u32;
        (x, y, x1 - x, y1 - y)
    }

    /// The texture coordinates of its corners in [`Item::corners`]'s
    /// order, half a pixel inside (no bleeding of the neighbours). The
    /// logo atlas is `size` wide and `size` × 9 / 16 high.
    pub fn uvs(&self, size: u32) -> [[f32; 2]; 4] {
        let (x, y, w, h) = self.pixels(size);
        let sx = size as f32;
        let sy = if self.atlas == Atlas::Logos {
            self.logo_height(size) as f32
        } else {
            sx
        };
        let (u0, v0) = ((x as f32 + 0.5) / sx, (y as f32 + 0.5) / sy);
        let (u1, v1) = (((x + w) as f32 - 0.5) / sx, ((y + h) as f32 - 0.5) / sy);
        [[u0, v1], [u1, v1], [u1, v0], [u0, v0]]
    }

    fn logo_height(&self, size: u32) -> u32 {
        (size as f32 * LOGO_ATLAS_ASPECT).round() as u32
    }
}

/// The poster atlas's cells: 18 posters (2 : 3) in the top three
/// quarters; below: the banner (16 : 1), the sign (7 : 1) and 9 stickers
/// (1 : 1), the stats board and the rider card (2 : 3), the map (4 : 3)
/// and 8 pennants.
pub mod cells {
    use super::{Atlas, Cell};

    pub const POSTERS: usize = 18;
    pub const STICKERS: usize = 9;
    pub const PENNANTS: usize = 8;

    fn c(x: f32, y: f32, w: f32, h: f32) -> Cell {
        Cell {
            atlas: Atlas::Posters,
            rect: [x, y, w, h],
        }
    }

    pub fn poster(i: usize) -> Cell {
        let i = i % POSTERS;
        c((i % 6) as f32 / 6.0, (i / 6) as f32 * 0.25, 1.0 / 6.0, 0.25)
    }
    pub fn banner() -> Cell {
        c(0.0, 0.75, 1.0, 1.0 / 16.0)
    }
    pub fn sign() -> Cell {
        c(0.0, 0.8125, 7.0 / 16.0, 1.0 / 16.0)
    }
    pub fn sticker(k: usize) -> Cell {
        c(
            7.0 / 16.0 + (k % STICKERS) as f32 / 16.0,
            0.8125,
            1.0 / 16.0,
            1.0 / 16.0,
        )
    }
    /// The "newk it" logo's cell of the logo atlas (the top half).
    pub fn newkit_logo() -> Cell {
        Cell {
            atlas: Atlas::Logos,
            rect: [0.0, 0.0, 1.0, 0.5],
        }
    }
    /// The AUMER*92 SERVICE*COURSE logo's cell (the bottom half).
    pub fn aumer_logo() -> Cell {
        Cell {
            atlas: Atlas::Logos,
            rect: [0.0, 0.5, 1.0, 0.5],
        }
    }
    pub fn stats() -> Cell {
        c(0.0, 0.875, 1.0 / 12.0, 0.125)
    }
    pub fn map() -> Cell {
        c(1.0 / 12.0, 0.875, 1.0 / 6.0, 0.125)
    }
    pub fn card() -> Cell {
        c(0.25, 0.875, 1.0 / 12.0, 0.125)
    }
    pub fn pennant(k: usize) -> Cell {
        c(
            1.0 / 3.0 + (k % PENNANTS) as f32 / 12.0,
            0.875,
            1.0 / 12.0,
            0.125,
        )
    }

    /// The photo atlas: 4 × 7 cells of 16 : 9.
    pub fn photo(i: usize) -> Cell {
        let i = i % 28;
        Cell {
            atlas: Atlas::Photos,
            rect: [
                (i % 4) as f32 * 0.25,
                (i / 4) as f32 * 0.140625,
                0.25,
                0.140625,
            ],
        }
    }
}

/// A world the rider has ridden (from the ride history).
#[derive(Debug, Clone, PartialEq)]
pub struct WorldRidden {
    /// The world's id (its package name).
    pub id: String,
    /// Its place as the souvenir names it ("Tenerife", "Black Forest").
    pub place: String,
    /// The year of the first ride there.
    pub year: u16,
    /// Distance ridden there (km).
    pub km: f64,
}

/// A place on the map of places ridden (a ride's start or a photo).
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub lat: f64,
    pub lon: f64,
    pub label: String,
}

/// What the rider earned (derived from the ride history and the garage
/// each time the workshop opens; never stored, Q38).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Earned {
    /// The worlds ridden, in the order first ridden (new ones append:
    /// the posters already hanging never move).
    pub worlds: Vec<WorldRidden>,
    /// Whether every world the app knows has a ride (the medal).
    pub every_world: bool,
    /// Events finished (Phase 5; their names).
    pub events: Vec<String>,
    /// Products bought or owned beyond the starter garage, in the order
    /// bought (Q38: an advert poster each).
    pub products: Vec<Product>,
    pub total_km: f64,
    pub total_climb_m: f64,
    /// This week's numbers and the last ride (the stats board).
    pub week_km: f64,
    pub week_climb_m: f64,
    pub last_ride: Option<(String, String)>,
    /// The places on the map.
    pub places: Vec<Place>,
}

impl Earned {
    /// The medals earned (in the rack's order).
    pub fn medals(&self) -> Vec<Medal> {
        let mut out: Vec<Medal> = KM_MEDALS
            .iter()
            .filter(|t| self.total_km >= **t)
            .map(|t| Medal::Km(*t as u32))
            .collect();
        out.extend(
            CLIMB_MEDALS
                .iter()
                .filter(|t| self.total_climb_m >= **t)
                .map(|t| Medal::Climb(*t as u32)),
        );
        if self.every_world {
            out.push(Medal::EveryWorld);
        }
        out
    }

    /// The trophies: one per world with at least 100 km ridden there, and
    /// one per event finished (at most 5).
    pub fn trophies(&self) -> usize {
        (self.worlds.iter().filter(|w| w.km >= 100.0).count() + self.events.len()).min(5)
    }
}

/// A photo for the wall (picked by `ocw_world::photo_wall`; its pixels
/// come with the atlas).
#[derive(Debug, Clone, PartialEq)]
pub struct WallPhoto {
    pub id: String,
    /// "Teide, 2026-11-18" (never a rider's name).
    pub caption: String,
    /// When it was taken (Unix s): the newest hangs on top.
    pub taken_unix: i64,
}

/// Everything the plan is made from.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DecorInput {
    /// The rider's seed (the hash of the account id or the local rider's
    /// id): [`seed_of`].
    pub seed: u64,
    /// The rider's name (the door's sign).
    pub rider: String,
    pub earned: Earned,
    /// The wall's photos, best first (at most [`PHOTOS_DESKTOP`]).
    pub photos: Vec<WallPhoto>,
    /// The owned jerseys (the rail).
    pub jerseys: Vec<JerseyLook>,
    /// A phone (9 photos, the smaller atlases).
    pub phone: bool,
    /// The game's time of day (minutes; the clock).
    pub minutes: u32,
}

/// The seed of an id (FNV-1a 64): the same on every device.
pub fn seed_of(id: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in id.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The plan: every item, and what the atlases hold.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plan {
    pub items: Vec<Item>,
}

impl Plan {
    /// The posters' atlas content: (cell, what to draw).
    pub fn poster_cells(&self) -> Vec<(Cell, PosterSpec)> {
        self.items
            .iter()
            .filter_map(|i| match &i.kind {
                ItemKind::Poster { cell, spec } => Some((*cell, spec.clone())),
                _ => None,
            })
            .collect()
    }

    /// The photos' cells: (cell, index into the input's photos).
    pub fn photo_cells(&self) -> Vec<(Cell, usize)> {
        self.items
            .iter()
            .filter_map(|i| match &i.kind {
                ItemKind::Photo { cell, index, .. } => Some((*cell, *index)),
                _ => None,
            })
            .collect()
    }

    pub fn posters(&self) -> Vec<&PosterSpec> {
        self.items
            .iter()
            .filter_map(|i| match &i.kind {
                ItemKind::Poster { spec, .. } => Some(spec),
                _ => None,
            })
            .collect()
    }

    pub fn photos(&self) -> Vec<&Item> {
        self.items
            .iter()
            .filter(|i| matches!(i.kind, ItemKind::Photo { .. }))
            .collect()
    }
}

/// A keep-out box (min, max) and what it protects.
#[derive(Debug, Clone, PartialEq)]
pub struct KeepOut {
    pub what: &'static str,
    pub min: Vec3,
    pub max: Vec3,
}

impl KeepOut {
    pub fn overlaps(&self, (lo, hi): (Vec3, Vec3)) -> bool {
        lo.cmplt(self.max).all() && hi.cmpgt(self.min).all()
    }
}

/// The keep-out volumes of a room (spec 4P *Nothing covers what the
/// rider works on*): the box 1.4 m around the stand's bike and 2.3 m high,
/// the rider's 0.7 m column at the mirror and the space between the rider,
/// the mirror and the dressing room's cameras, 0.15 m around the mirror's
/// glass, in front of every hook's bike and card, and 0.5 m around every
/// suggested camera eye (`eyes`).
pub fn keep_out(l: &Layout, eyes: &[Vec3]) -> Vec<KeepOut> {
    let mut out = Vec::new();
    let sb = l.stand_bike.0;
    out.push(KeepOut {
        what: "the stand's bike",
        min: Vec3::new(sb.x - 0.65 - 1.4, 0.0, sb.z - 0.15 - 1.4),
        max: Vec3::new(sb.x + 0.65 + 1.4, 2.3, sb.z + 0.15 + 1.4),
    });
    let (feet, _) = l.mirror_rider();
    out.push(KeepOut {
        what: "the rider's column",
        min: Vec3::new(feet.x - 0.7, 0.006, feet.z - 0.7),
        max: Vec3::new(feet.x + 0.7, 2.3, feet.z + 0.7),
    });
    let (glass, half) = l.mirror_glass();
    let dress = [l.dress_view(false).eye, l.dress_view(true).eye];
    let lo = dress.iter().fold(feet.min(glass), |a, b| a.min(*b));
    let hi = dress.iter().fold(feet.max(glass), |a, b| a.max(*b));
    out.push(KeepOut {
        what: "between the rider, the mirror and the dressing room's cameras",
        min: Vec3::new(lo.x, 0.006, lo.z - 0.3),
        max: Vec3::new(hi.x, 2.3, hi.z + 0.3),
    });
    out.push(KeepOut {
        what: "the mirror's glass",
        min: Vec3::new(
            glass.x - 0.3,
            glass.y - half.y - 0.15,
            glass.z - half.x - 0.15,
        ),
        max: Vec3::new(
            glass.x + 0.1,
            glass.y + half.y + 0.15,
            glass.z + half.x + 0.15,
        ),
    });
    for h in &l.hooks {
        out.push(KeepOut {
            what: "a hook's bike and card",
            min: Vec3::new(h.hook.x - 0.62, 0.15, BACK_WALL_Z - 0.01),
            max: Vec3::new(h.hook.x + 0.62, h.hook.y + 0.2, BACK_WALL_Z + 1.2),
        });
    }
    for e in eyes {
        out.push(KeepOut {
            what: "a camera's eye",
            min: *e - Vec3::splat(0.5),
            max: *e + Vec3::splat(0.5),
        });
    }
    out
}

/// The layout's suggested camera eyes (for [`keep_out`]).
pub fn suggested_eyes(l: &Layout) -> Vec<Vec3> {
    let mut v = vec![
        l.overview_view().eye,
        l.stand_view().eye,
        l.mirror_view().eye,
        l.bench_view().eye,
        l.dress_view(false).eye,
        l.dress_view(true).eye,
        l.try_on_view().eye,
    ];
    v.extend((0..l.hooks.len()).map(|i| l.wall_view(i).eye));
    v
}

/// A wall slot for a poster: wall, centre on the face, size.
fn poster_slots(l: &Layout) -> Vec<(Wall, Vec3)> {
    let (lo, hi) = l.bounds;
    let mut out = Vec::new();
    let y = 1.6;
    // The back wall's free ends beyond the first and the "+" hook.
    let first = l.hooks[0].hook.x - 0.62;
    let last = l.hooks[l.hooks.len() - 1].hook.x + 0.62;
    let mut x = first - 0.65;
    while x - 0.25 > lo.x + 0.15 {
        out.push((Wall::Back, Vec3::new(x, y, lo.z)));
        x -= 0.7;
    }
    let mut x = last + 0.65;
    while x + 0.25 < hi.x - 0.15 {
        out.push((Wall::Back, Vec3::new(x, y, lo.z)));
        x += 0.7;
    }
    // The left wall: a part advert between the bench and the back corner,
    // two near the front.
    out.push((Wall::Left, Vec3::new(lo.x, y, -2.6)));
    out.push((Wall::Left, Vec3::new(lo.x, y, 3.45)));
    out.push((Wall::Left, Vec3::new(lo.x, y, 4.3)));
    // The right wall: one event poster towards the front.
    out.push((Wall::Right, Vec3::new(hi.x, y, 4.35)));
    // The front wall's far end (wide rooms).
    let (photos, size) = photo_wall_area(l);
    let mut x = photos.x + size.x * 0.5 + 0.55;
    while x + 0.3 < hi.x - 0.3 {
        out.push((Wall::Front, Vec3::new(x, y, hi.z)));
        x += 0.75;
    }
    out
}

/// The "newk it" logo's and the AUMER*92 logo's widths on the back wall
/// (m; AUMER*92 a bit narrower), the gap between them and the height of
/// the lower one's bottom edge (above the hooks' keep-out volume).
pub const LOGO_NEWKIT_W: f32 = 1.5;
pub const LOGO_AUMER_W: f32 = 1.1;
const LOGO_GAP: f32 = 0.04;
const LOGO_BOTTOM: f32 = 2.82;

/// The poster size (m: 2 : 3).
pub const POSTER: Vec2 = Vec2::new(0.5, 0.75);

/// The posters of a rider: the seeded start set of 3 (Q38), then the
/// earned ones – a souvenir per world ridden, an event poster per event
/// finished, an advert per product bought or owned – in the order earned.
pub fn posters_for(seed: u64, earned: &Earned) -> Vec<PosterSpec> {
    let mut rng = Rng::new(seed);
    let mut pool: Vec<Template> = Template::START.to_vec();
    let mut out = Vec::new();
    for _ in 0..START_POSTERS {
        let k = (rng.next_u64() % pool.len() as u64) as usize;
        let t = pool.remove(k);
        out.push(PosterSpec::new(
            t,
            (rng.next_u64() % crate::posters::PALETTES as u64) as u8,
            (rng.next_u64() % 2) as u8,
        ));
    }
    for w in &earned.worlds {
        let p = w.place.to_lowercase();
        let t = if p.contains("forest") || p.contains("wald") {
            Template::SouvenirForest
        } else if p.contains("coast") || p.contains("riviera") || p.contains("bay") {
            Template::SouvenirCoast
        } else {
            Template::SouvenirPeak
        };
        let k = seed_of(&w.id) ^ seed;
        out.push(
            PosterSpec::new(t, (k % 3) as u8, ((k >> 8) % 2) as u8).with_place(&w.place, w.year),
        );
    }
    for (i, e) in earned.events.iter().enumerate() {
        let k = seed_of(e) ^ seed;
        out.push(
            PosterSpec::new(Template::WorldEvent, (k % 3) as u8, (i % 2) as u8).with_place(e, 2026),
        );
    }
    let mut seen: Vec<Product> = Vec::new();
    for p in &earned.products {
        if seen.contains(p) {
            continue;
        }
        seen.push(*p);
        let k = seed ^ ((*p as u64 + 1) * 0x9E37);
        let t = Template::advert(*p, k);
        // Never the same poster twice (the brand's advert may be in the
        // start set already: another palette then).
        let mut spec = PosterSpec::new(t, (k % 3) as u8, ((k >> 5) % 2) as u8);
        while out
            .iter()
            .any(|s| (s.template, s.palette) == (spec.template, spec.palette))
        {
            spec.palette = (spec.palette + 1) % crate::posters::PALETTES;
        }
        out.push(spec);
    }
    out
}

/// The plan of a room (pure, deterministic for its input).
pub fn decor_plan(l: &Layout, input: &DecorInput) -> Plan {
    let mut items = Vec::new();
    let (lo, hi) = l.bounds;
    let mut rng = Rng::new(input.seed ^ 0xDEC0);
    // Posters into the slots in a seeded order (the layout stays seeded:
    // Q38 leaves rearranging undecided).
    let mut slots = poster_slots(l);
    for i in (1..slots.len()).rev() {
        let j = (rng.next_u64() % (i as u64 + 1)) as usize;
        slots.swap(i, j);
    }
    let posters = posters_for(input.seed, &input.earned);
    for (k, (spec, (wall, at))) in posters
        .into_iter()
        .take(cells::POSTERS)
        .zip(slots)
        .enumerate()
    {
        items.push(Item::on_wall(
            ItemKind::Poster {
                cell: cells::poster(k),
                spec,
            },
            wall,
            at,
            POSTER,
            0.004,
        ));
    }
    // The back wall above the hooks: the "newk it" logo over the middle
    // with AUMER*92 SERVICE*COURSE directly under it (a bit narrower,
    // centred; both above the hooks' keep-out volume), the pennants of the
    // worlds ridden along a string.
    let banner_w = LOGO_NEWKIT_W;
    let cell_h = LOGO_ATLAS_ASPECT * 0.5; // a logo cell's height over its width
    let aumer_h = LOGO_AUMER_W * cell_h;
    let newkit_h = LOGO_NEWKIT_W * cell_h;
    let aumer_y = LOGO_BOTTOM + aumer_h * 0.5;
    let newkit_y = LOGO_BOTTOM + aumer_h + LOGO_GAP + newkit_h * 0.5;
    items.push(Item::on_wall(
        ItemKind::Logo {
            cell: cells::aumer_logo(),
        },
        Wall::Back,
        Vec3::new(0.0, aumer_y, lo.z),
        Vec2::new(LOGO_AUMER_W, aumer_h),
        0.006,
    ));
    items.push(Item::on_wall(
        ItemKind::Logo {
            cell: cells::newkit_logo(),
        },
        Wall::Back,
        Vec3::new(0.0, newkit_y, lo.z),
        Vec2::new(LOGO_NEWKIT_W, newkit_h),
        0.006,
    ));
    let pennants: Vec<usize> = (0..input.earned.worlds.len().min(cells::PENNANTS)).collect();
    if !pennants.is_empty() {
        let span = hi.x - 0.4 - (banner_w * 0.5 + 0.2);
        items.push(Item::on_wall(
            ItemKind::String,
            Wall::Back,
            Vec3::new(0.0, 2.93, lo.z),
            Vec2::new(2.0 * (hi.x - 0.4), 0.01),
            0.003,
        ));
        for (n, k) in pennants.iter().enumerate() {
            // Alternately left and right of the banner, outwards.
            let side = if n % 2 == 0 { -1.0 } else { 1.0 };
            let step = (n / 2) as f32;
            let x = side * (banner_w * 0.5 + 0.35 + step * (span / 4.0).clamp(0.3, 0.6));
            if x.abs() > hi.x - 0.3 {
                continue;
            }
            items.push(Item::on_wall(
                ItemKind::Pennant {
                    cell: cells::pennant(*k),
                },
                Wall::Back,
                Vec3::new(x, 2.84, lo.z),
                Vec2::new(0.2, 0.17),
                0.004,
            ));
        }
        // And a second string under the ceiling near the front, as long as
        // its pennants need.
        let (x0, x1) = (3.4 - 0.7 * pennants.len().min(5) as f32, 3.4);
        items.push(Item::on_wall(
            ItemKind::String,
            Wall::Front,
            Vec3::new((x0 + x1) * 0.5, 2.93, hi.z),
            Vec2::new(x1 - x0, 0.01),
            0.01,
        ));
        for (n, k) in pennants.iter().enumerate().take(5) {
            items.push(Item::on_wall(
                ItemKind::Pennant {
                    cell: cells::pennant(*k),
                },
                Wall::Front,
                Vec3::new(3.0 - n as f32 * 0.7, 2.84, hi.z),
                Vec2::new(0.2, 0.17),
                0.004,
            ));
        }
    }
    // The left wall: the clock above the pegboard, the stats board between
    // the shelf and the front; on the floor a mat in front of the bench, a
    // parts bin and an oil spot.
    items.push(Item::on_wall(
        ItemKind::Clock {
            minutes: input.minutes % (24 * 60),
        },
        Wall::Left,
        Vec3::new(lo.x, 2.6, l.bench.z),
        Vec2::new(0.34, 0.34),
        0.05,
    ));
    items.push(Item::on_wall(
        ItemKind::StatsBoard {
            cell: cells::stats(),
        },
        Wall::Left,
        Vec3::new(lo.x, 1.55, 2.45),
        Vec2::new(0.6, 0.9),
        0.03,
    ));
    items.push(Item::on_floor(
        ItemKind::Mat,
        Vec3::new(lo.x + 1.15, 0.0, l.bench.z),
        Vec2::new(0.7, 1.6),
        0.004,
    ));
    items.push(Item::on_floor(
        ItemKind::Bin,
        Vec3::new(lo.x + 0.3, 0.0, 2.05),
        Vec2::new(0.4, 0.3),
        0.32,
    ));
    items.push(Item::on_floor(
        ItemKind::OilSpot,
        Vec3::new(lo.x + 1.0, 0.0, -2.45),
        Vec2::new(0.35, 0.25),
        0.001,
    ));
    // The right wall, the dressing room: the jersey rail between the back
    // corner and the locker, the locker's stickers and rider card, the
    // medal rack, the framed kit, the trophy shelf; the mat where the
    // rider stands, a plant in the front-right corner.
    let rail_z = (lo.z + 0.15, -2.15);
    items.push(Item::on_wall(
        ItemKind::Rail,
        Wall::Right,
        Vec3::new(hi.x, 1.92, (rail_z.0 + rail_z.1) * 0.5),
        Vec2::new(rail_z.1 - rail_z.0, 0.03),
        0.05,
    ));
    let jerseys = &input.jerseys;
    if !jerseys.is_empty() {
        let n = jerseys.len().min(8);
        let span = rail_z.1 - rail_z.0 - 0.36;
        for (k, j) in jerseys.iter().take(n).enumerate() {
            let t = if n == 1 {
                0.5
            } else {
                k as f32 / (n - 1) as f32
            };
            let mut it = Item::on_wall(
                ItemKind::Jersey { look: *j },
                Wall::Right,
                Vec3::new(hi.x, 1.6, rail_z.0 + 0.18 + span * t),
                Vec2::new(0.36, 0.56),
                0.008 + 0.005 * k as f32,
            );
            it.layer = k as u32;
            items.push(it);
        }
    }
    let locker_face = hi.x - 0.592;
    for k in 0..5 {
        let mut it = Item::on_wall(
            ItemKind::Sticker {
                cell: cells::sticker(k),
            },
            Wall::Right,
            Vec3::new(
                locker_face,
                1.0 + rng.range(-0.25, 0.35),
                -1.85 + (k % 2) as f32 * 0.4 + rng.range(-0.08, 0.08),
            ),
            Vec2::new(0.1, 0.1),
            0.002,
        );
        it.tilt = rng.range(-0.25, 0.25);
        items.push(it);
    }
    items.push(Item::on_wall(
        ItemKind::RiderCard {
            cell: cells::card(),
        },
        Wall::Right,
        Vec3::new(locker_face, 1.5, -1.45),
        Vec2::new(0.2, 0.3),
        0.003,
    ));
    let medals = input.earned.medals();
    items.push(Item::on_wall(
        ItemKind::MedalRack,
        Wall::Right,
        Vec3::new(hi.x, 1.72, 2.2),
        Vec2::new(0.6, 0.04),
        0.04,
    ));
    for (k, m) in medals.iter().enumerate() {
        items.push(Item::on_wall(
            ItemKind::Medal { kind: *m },
            Wall::Right,
            Vec3::new(hi.x, 1.52, 1.96 + k as f32 * 0.075),
            Vec2::new(0.07, 0.36),
            0.012,
        ));
    }
    items.push(Item::on_wall(
        ItemKind::FramedKit,
        Wall::Right,
        Vec3::new(hi.x, 1.6, 2.98),
        Vec2::new(0.62, 0.75),
        0.045,
    ));
    items.push(Item::on_wall(
        ItemKind::TrophyShelf,
        Wall::Right,
        Vec3::new(hi.x, 1.15, 3.75),
        Vec2::new(0.6, 0.03),
        0.06,
    ));
    for k in 0..input.earned.trophies() {
        let size = 0.14 + 0.03 * ((k + 1) % 3) as f32;
        items.push(Item::on_wall(
            ItemKind::Trophy { size },
            Wall::Right,
            Vec3::new(hi.x, 1.165 + size * 0.5, 3.53 + k as f32 * 0.11),
            Vec2::new(0.09, size),
            0.05,
        ));
    }
    let (feet, _) = l.mirror_rider();
    items.push(Item::on_floor(
        ItemKind::Mat,
        Vec3::new(feet.x, 0.0, feet.z),
        Vec2::new(0.6, 0.9),
        0.004,
    ));
    items.push(Item::on_floor(
        ItemKind::Plant,
        Vec3::new(hi.x - 0.35, 0.0, hi.z - 0.35),
        Vec2::new(0.45, 0.45),
        0.95,
    ));
    // The front wall: the sign over the side door, the photo wall in the
    // middle (a cork board, the photos pinned, taped, clipped), the map
    // of places ridden right of it, picture lights over it.
    let (door, dsize) = l.side_door;
    items.push(Item::on_wall(
        ItemKind::Sign {
            cell: cells::sign(),
        },
        Wall::Front,
        Vec3::new(door.x, dsize.y + 0.32, hi.z),
        Vec2::new(1.05, 0.15),
        0.02,
    ));
    let (wall_c, wall_size) = photo_wall_area(l);
    items.push(Item::on_wall(
        ItemKind::PinBoard,
        Wall::Front,
        wall_c,
        wall_size + Vec2::new(0.2, 0.2),
        0.015,
    ));
    let max_photos = if input.phone {
        PHOTOS_PHONE
    } else {
        PHOTOS_DESKTOP
    };
    items.extend(pin_board(
        input.seed,
        &input.photos[..input.photos.len().min(max_photos)],
        wall_c + Wall::Front.normal() * 0.015,
        wall_size,
    ));
    for k in 0..3 {
        items.push(Item::on_wall(
            ItemKind::PictureLight,
            Wall::Front,
            Vec3::new(
                wall_c.x + (k as f32 - 1.0) * wall_size.x * 0.33,
                wall_c.y + wall_size.y * 0.5 + 0.15,
                hi.z,
            ),
            Vec2::new(0.7, 0.04),
            0.05,
        ));
    }
    items.push(Item::on_wall(
        ItemKind::Map { cell: cells::map() },
        Wall::Front,
        // Over the roller door.
        Vec3::new(l.shutter.0.x, 3.05, hi.z),
        Vec2::new(0.8, 0.6),
        0.02,
    ));
    Plan { items }
}

/// The photo wall's area on the front wall: its centre (on the face) and
/// size (up to 4 m × 1.9 m, from 0.7 to 2.6 m high), beside the places of
/// the start room's objects ([`Layout::wall_places`]).
pub fn photo_wall_area(l: &Layout) -> (Vec3, Vec2) {
    let x0 = l.wall_places_span().1 + 0.35;
    let x1 = (x0 + 4.0).min(l.bounds.1.x - 0.15);
    (
        Vec3::new((x0 + x1) * 0.5, 1.65, FRONT_Z),
        Vec2::new(x1 - x0, 1.9),
    )
}

/// The photo sizes (16 : 9): large, medium, small (m).
pub const PHOTO_SIZES: [Vec2; 3] = [
    Vec2::new(0.6, 0.3375),
    Vec2::new(0.42, 0.236),
    Vec2::new(0.32, 0.18),
];

/// The pin board (Q39): `photos` (best first) in a jittered grid over
/// the area, the two best large, the next six medium, the rest small,
/// each tilted by up to [`MAX_TILT`] and shifted so some overlap, none
/// covering more than [`MAX_COVER`] of one under it; the newest on top
/// (its `layer`). Deterministic for the seed.
pub fn pin_board(seed: u64, photos: &[WallPhoto], centre: Vec3, area: Vec2) -> Vec<Item> {
    let n = photos.len();
    if n == 0 {
        return Vec::new();
    }
    let mut rng = Rng::new(seed ^ 0x9A0B_0A2D);
    let cols = ((n as f32 * area.x / area.y).sqrt().ceil() as usize).clamp(1, n);
    let rows = n.div_ceil(cols);
    let cell = Vec2::new(area.x / cols as f32, area.y / rows as f32);
    // The newest on top: the stacking order by time taken.
    let mut by_time: Vec<usize> = (0..n).collect();
    by_time.sort_by_key(|i| (photos[*i].taken_unix, *i));
    let mut layer = vec![0u32; n];
    for (rank, i) in by_time.iter().enumerate() {
        layer[*i] = rank as u32 + 1;
    }
    // Grid cells in a seeded order (the best photos not always top left).
    let mut order: Vec<usize> = (0..cols * rows).collect();
    for i in (1..order.len()).rev() {
        let j = (rng.next_u64() % (i as u64 + 1)) as usize;
        order.swap(i, j);
    }
    let across = Wall::Front.across();
    let mut out: Vec<Item> = Vec::new();
    for k in 0..n {
        // Its size by rank, made to fit its grid cell (so a photo at its
        // cell's middle is never covered by a third: the fallback below).
        let size = PHOTO_SIZES[match k {
            0 | 1 => 0,
            2..=7 => 1,
            _ => 2,
        }];
        let size = size
            * (cell.x * 0.98 / size.x)
                .min(cell.y * 0.98 / size.y)
                .min(1.0);
        let g = order[k];
        let (gx, gy) = ((g % cols) as f32, (g / cols) as f32);
        let base = centre
            + across * ((gx + 0.5) * cell.x - area.x * 0.5)
            + Vec3::Y * (area.y * 0.5 - (gy + 0.5) * cell.y);
        let fastener = match rng.next_u64() % 3 {
            0 => Fastener::Pin,
            1 => Fastener::Tape,
            _ => Fastener::Clip,
        };
        let mut placed = None;
        for attempt in 0..12 {
            let shrink = 1.0 - attempt as f32 / 12.0;
            let tilt = rng.range(-MAX_TILT, MAX_TILT) * shrink.max(0.3);
            let jitter = Vec2::new(
                rng.range(-0.45, 0.45) * cell.x,
                rng.range(-0.4, 0.4) * cell.y,
            ) * shrink;
            let mut it = Item::on_wall(
                ItemKind::Photo {
                    cell: cells::photo(k),
                    index: k,
                    fastener,
                },
                Wall::Front,
                base + across * jitter.x + Vec3::Y * jitter.y,
                size,
                0.004,
            );
            it.tilt = tilt;
            it.layer = layer[k];
            if inside_area(&it, centre, area) && covers_ok(&it, &out) {
                placed = Some(it);
                break;
            }
        }
        let it = placed.unwrap_or_else(|| {
            let mut it = Item::on_wall(
                ItemKind::Photo {
                    cell: cells::photo(k),
                    index: k,
                    fastener,
                },
                Wall::Front,
                base,
                size,
                0.004,
            );
            it.layer = layer[k];
            // Straight at its cell's middle, smaller until it fits.
            while !covers_ok(&it, &out) && it.size.x > 0.12 {
                it.size *= 0.85;
            }
            it
        });
        out.push(it);
    }
    // Drawn from the bottom of the stack up, each a millimetre further out.
    out.sort_by_key(|i| i.layer);
    for it in &mut out {
        it.centre += Wall::Front.normal() * 0.0012 * it.layer as f32;
    }
    out
}

fn inside_area(it: &Item, centre: Vec3, area: Vec2) -> bool {
    let across = Wall::Front.across();
    it.corners(0.0).iter().all(|c| {
        let d = *c - centre;
        d.dot(across).abs() <= area.x * 0.5 + 0.02 && d.y.abs() <= area.y * 0.5 + 0.02
    })
}

/// The corners of a wall item's face in the wall's 2D frame.
pub fn quad_2d(it: &Item) -> [Vec2; 4] {
    let w = it.wall.unwrap_or(Wall::Front);
    let a = w.across();
    it.corners(0.0).map(|c| Vec2::new(c.dot(a), c.y))
}

/// The area of the overlap of two convex quads (Sutherland–Hodgman).
pub fn overlap_area(a: &[Vec2; 4], b: &[Vec2; 4]) -> f32 {
    let mut poly: Vec<Vec2> = a.to_vec();
    let orient = |q: &[Vec2; 4]| {
        let s: f32 = (0..4).map(|i| q[i].perp_dot(q[(i + 1) % 4])).sum();
        s.signum()
    };
    let sb = orient(b);
    for i in 0..4 {
        let (p, q) = (b[i], b[(i + 1) % 4]);
        let inside = |v: Vec2| (q - p).perp_dot(v - p) * sb >= 0.0;
        let mut next = Vec::new();
        for j in 0..poly.len() {
            let (s, e) = (poly[j], poly[(j + 1) % poly.len()]);
            let (si, ei) = (inside(s), inside(e));
            if ei {
                if !si {
                    next.push(intersect(s, e, p, q));
                }
                next.push(e);
            } else if si {
                next.push(intersect(s, e, p, q));
            }
        }
        poly = next;
        if poly.is_empty() {
            return 0.0;
        }
    }
    let n = poly.len();
    ((0..n)
        .map(|i| poly[i].perp_dot(poly[(i + 1) % n]))
        .sum::<f32>()
        * 0.5)
        .abs()
}

fn intersect(s: Vec2, e: Vec2, p: Vec2, q: Vec2) -> Vec2 {
    let d = e - s;
    let r = q - p;
    let den = d.perp_dot(r);
    if den.abs() < 1e-12 {
        return e;
    }
    let t = (p - s).perp_dot(r) / den;
    s + d * t
}

fn area_of(it: &Item) -> f32 {
    it.size.x * it.size.y
}

/// Whether `it` laid on top of (or under) the photos `placed` keeps every
/// overlap within [`MAX_COVER`] of the lower photo.
fn covers_ok(it: &Item, placed: &[Item]) -> bool {
    let q = quad_2d(it);
    placed.iter().all(|o| {
        let a = overlap_area(&q, &quad_2d(o));
        let lower = if o.layer < it.layer { o } else { it };
        a <= MAX_COVER * area_of(lower) * 0.98
    })
}

// --- Meshes -----------------------------------------------------------

/// The decoration's materials: the posters (the poster atlas), the
/// photos (the photo atlas), painted and metal things (vertex colours),
/// light (emissive).
pub const MATERIALS: [&str; 6] = [
    "decor_poster",
    "decor_photo",
    "decor_paint",
    "decor_metal",
    "decor_glow",
    "decor_logo",
];

fn lin(c: u32) -> [f32; 4] {
    let f = |v: u32| {
        let s = (v & 0xFF) as f32 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    [f(c >> 16), f(c >> 8), f(c), 1.0]
}

/// One material's triangles while built.
#[derive(Default)]
pub(super) struct Mesh {
    pub(super) s: Shape,
}

impl Mesh {
    pub(super) fn quad(
        &mut self,
        q: [Vec3; 4],
        n: Vec3,
        uv: Option<[[f32; 2]; 4]>,
        colour: Option<u32>,
    ) {
        let b = self.s.positions.len();
        self.s.positions.extend(q);
        self.s.normals.extend([n; 4]);
        self.s
            .indices
            .extend([0, 1, 2, 0, 2, 3].map(|k| b as u32 + k));
        if let Some(uv) = uv {
            self.s.uv_from(b, |k| uv[k]);
        }
        if let Some(c) = colour {
            let c = lin(c);
            self.s.colour_from(b, |_| c);
        }
    }

    pub(super) fn cuboid(&mut self, c: Vec3, half: Vec3, rot: Quat, colour: u32) {
        let b = self.s.positions.len();
        self.s.cuboid(c, half, rot);
        let c = lin(colour);
        self.s.colour_from(b, |_| c);
    }

    fn disc(&mut self, c: Vec3, n: Vec3, r: f32, sides: u32, colour: u32) {
        let b = self.s.positions.len() as u32;
        let u = n.any_orthonormal_vector();
        let v = n.cross(u);
        self.s.positions.push(c);
        self.s.normals.push(n);
        for k in 0..sides {
            let a = k as f32 / sides as f32 * TAU;
            self.s.positions.push(c + (u * a.cos() + v * a.sin()) * r);
            self.s.normals.push(n);
        }
        for k in 0..sides {
            self.s
                .indices
                .extend([b, b + 1 + k, b + 1 + (k + 1) % sides]);
        }
        let c = lin(colour);
        self.s.colour_from(b as usize, |_| c);
    }

    fn poly(&mut self, pts: &[Vec3], n: Vec3, colour: u32) {
        // A convex fan.
        let b = self.s.positions.len() as u32;
        self.s.positions.extend(pts);
        self.s.normals.extend(std::iter::repeat_n(n, pts.len()));
        for k in 1..pts.len() as u32 - 1 {
            self.s.indices.extend([b, b + k, b + k + 1]);
        }
        let c = lin(colour);
        self.s.colour_from(b as usize, |_| c);
    }

    pub(super) fn tube(&mut self, a: Vec3, b: Vec3, r: f32, colour: u32) {
        let from = self.s.positions.len();
        self.s.tube(a, b, r, r, 6, true);
        let c = lin(colour);
        self.s.colour_from(from, |_| c);
    }
}

/// The decoration as one model: a node `decor` with one primitive per
/// material ([`MATERIALS`]; the textured ones carry their atlas's texture
/// coordinates for an atlas `atlas_size` wide), in the room's frame.
pub fn decor_model(plan: &Plan, atlas_size: u32) -> Model {
    let mut poster = Mesh::default();
    let mut photo = Mesh::default();
    let mut paint = Mesh::default();
    let mut metal = Mesh::default();
    let mut glow = Mesh::default();
    let mut logo = Mesh::default();
    for it in &plan.items {
        let n = it.wall.map_or(Vec3::Y, Wall::normal);
        let across = it.wall.map_or(Vec3::X, Wall::across);
        let lift = it.depth.max(0.002);
        match &it.kind {
            ItemKind::Logo { cell } => {
                logo.quad(it.corners(lift), n, Some(cell.uvs(atlas_size)), None);
            }
            ItemKind::Poster { cell, .. }
            | ItemKind::Sign { cell }
            | ItemKind::Banner { cell }
            | ItemKind::StatsBoard { cell }
            | ItemKind::Map { cell }
            | ItemKind::RiderCard { cell }
            | ItemKind::Sticker { cell } => {
                poster.quad(it.corners(lift), n, Some(cell.uvs(atlas_size)), None);
                // A board's or sign's edge (frame) behind it.
                if matches!(
                    it.kind,
                    ItemKind::Sign { .. } | ItemKind::StatsBoard { .. } | ItemKind::Map { .. }
                ) {
                    let (c, h, ax) = it.obb();
                    paint.cuboid(
                        c - n * 0.001,
                        Vec3::new(h.x + 0.02, h.y + 0.02, h.z),
                        Quat::from_mat3(&glam::Mat3::from_cols(ax[0], ax[1], ax[2])),
                        0x6B5645,
                    );
                }
            }
            ItemKind::Pennant { cell } => {
                // A triangle hanging from the string: the cell's top edge.
                let q = it.corners(lift);
                let uv = cell.uvs(atlas_size);
                let b = poster.s.positions.len();
                let tip = (q[0] + q[1]) * 0.5;
                poster.s.positions.extend([q[3], tip, q[2]]);
                poster.s.normals.extend([n; 3]);
                poster
                    .s
                    .indices
                    .extend([b as u32, b as u32 + 1, b as u32 + 2]);
                let tip_uv = [(uv[0][0] + uv[1][0]) * 0.5, uv[0][1]];
                let tri_uv = [uv[3], tip_uv, uv[2]];
                poster.s.uv_from(b, |k| tri_uv[k]);
            }
            ItemKind::Photo { cell, fastener, .. } => {
                photo.quad(it.corners(lift), n, Some(cell.uvs(atlas_size)), None);
                let q = it.corners(lift + 0.001);
                let top = (q[2] + q[3]) * 0.5;
                let up = (q[3] - q[0]).normalize_or_zero();
                let side = (q[2] - q[3]).normalize_or_zero();
                match fastener {
                    Fastener::Pin => metal.disc(top - up * 0.02 + n * 0.004, n, 0.009, 8, 0xC0392B),
                    Fastener::Clip => metal.cuboid(
                        top + n * 0.004,
                        Vec3::new(0.018, 0.03, 0.004),
                        Quat::from_mat3(&glam::Mat3::from_cols(side, up, n)),
                        0x2C2E33,
                    ),
                    Fastener::Tape => {
                        for s in [-1.0f32, 1.0] {
                            let c = top + side * s * it.size.x * 0.45;
                            let r = Quat::from_axis_angle(n, s * 0.7);
                            let (a, b) = (r * side * 0.035, r * up * 0.012);
                            paint.quad(
                                [c - a - b, c + a - b, c + a + b, c - a + b].map(|p| p + n * 0.002),
                                n,
                                None,
                                Some(0xF3EBC8),
                            );
                        }
                    }
                }
            }
            ItemKind::PinBoard => {
                let (c, h, _) = it.obb();
                paint.cuboid(c, Vec3::new(h.x, h.y, h.z), rot_of(it), 0xB88A5A);
                // Its frame.
                for s in [-1.0f32, 1.0] {
                    paint.cuboid(
                        c + Vec3::Y * s * (h.y + 0.015) + n * 0.004,
                        Vec3::new(h.x + 0.03, 0.015, h.z + 0.004),
                        rot_of(it),
                        0x5C4030,
                    );
                    paint.cuboid(
                        c + across * s * (h.x + 0.015) + n * 0.004,
                        Vec3::new(0.015, h.y + 0.03, h.z + 0.004),
                        rot_of(it),
                        0x5C4030,
                    );
                }
            }
            ItemKind::String => {
                let a = it.centre - across * it.size.x * 0.5 + n * 0.01;
                let b = it.centre + across * it.size.x * 0.5 + n * 0.01;
                paint.tube(a, b, 0.003, 0xE8E2D0);
            }
            ItemKind::Clock { minutes } => {
                let c = it.centre + n * 0.03;
                paint.disc(c, n, it.size.x * 0.5, 20, 0x2C2E33);
                paint.disc(c + n * 0.004, n, it.size.x * 0.44, 20, 0xF4F1EA);
                for k in 0..12 {
                    let a = k as f32 / 12.0 * TAU;
                    let d = across * a.sin() + Vec3::Y * a.cos();
                    let p = c + n * 0.006 + d * it.size.x * 0.38;
                    paint.cuboid(p, Vec3::splat(0.008), Quat::IDENTITY, 0x2C2E33);
                }
                let h = (*minutes as f32 / 720.0) * TAU;
                let m = (*minutes % 60) as f32 / 60.0 * TAU;
                for (a, len, w) in [(h, 0.08, 0.008), (m, 0.12, 0.005)] {
                    let d = across * a.sin() + Vec3::Y * a.cos();
                    let mid = c + n * 0.009 + d * len * 0.5;
                    paint.cuboid(
                        mid,
                        Vec3::new(w, len * 0.5, 0.002),
                        Quat::from_mat3(&glam::Mat3::from_cols(d.cross(n), d, n)),
                        0x1B1B1B,
                    );
                }
            }
            ItemKind::Jersey { look } => jersey_mesh(&mut paint, it, look),
            ItemKind::Rail | ItemKind::MedalRack | ItemKind::TrophyShelf => {
                let a = it.centre - across * it.size.x * 0.5 + n * it.depth * 0.6;
                let b = it.centre + across * it.size.x * 0.5 + n * it.depth * 0.6;
                if matches!(it.kind, ItemKind::TrophyShelf) {
                    paint.cuboid(
                        it.centre + n * it.depth * 0.5,
                        Vec3::new(it.size.x * 0.5, 0.012, it.depth * 0.5),
                        rot_of(it),
                        0xB57E48,
                    );
                } else {
                    metal.tube(a, b, 0.008, 0xA2A7AC);
                    for e in [a, b] {
                        metal.tube(e, e - n * it.depth * 0.6, 0.006, 0xA2A7AC);
                    }
                }
            }
            ItemKind::Medal { kind } => {
                let colour = match kind {
                    Medal::Km(100) => 0xB87333,
                    Medal::Km(1000) => 0xC0C0C0,
                    Medal::Km(5000) => 0xD4AF37,
                    Medal::Km(_) => 0xE5E4E2,
                    Medal::Climb(_) => 0x2E86AB,
                    Medal::EveryWorld => 0x97CC04,
                };
                let ribbon = match kind {
                    Medal::Climb(_) => 0xF6F7F9,
                    _ => 0xC0392B,
                };
                let top = it.centre + Vec3::Y * it.size.y * 0.5 + n * 0.006;
                let disc_c = it.centre - Vec3::Y * (it.size.y * 0.5 - 0.035) + n * 0.01;
                paint.poly(
                    &[
                        top - across * 0.018,
                        disc_c - across * 0.012 + Vec3::Y * 0.03 - n * 0.003,
                        disc_c + across * 0.012 + Vec3::Y * 0.03 - n * 0.003,
                        top + across * 0.018,
                    ],
                    n,
                    ribbon,
                );
                metal.disc(disc_c, n, 0.034, 12, colour);
            }
            ItemKind::Trophy { size } => {
                let base = it.centre - Vec3::Y * size * 0.5 + n * 0.035;
                metal.cuboid(
                    base + Vec3::Y * 0.015,
                    Vec3::new(0.035, 0.015, 0.03),
                    Quat::IDENTITY,
                    0x2C2E33,
                );
                metal.tube(
                    base + Vec3::Y * 0.03,
                    base + Vec3::Y * size * 0.45,
                    0.008,
                    0xD4AF37,
                );
                metal.tube(
                    base + Vec3::Y * size * 0.45,
                    base + Vec3::Y * size,
                    0.032,
                    0xD4AF37,
                );
            }
            ItemKind::FramedKit => {
                let (c, h, _) = it.obb();
                paint.cuboid(c, h, rot_of(it), 0x2C2E33);
                paint.cuboid(
                    c + n * 0.003,
                    Vec3::new(h.x - 0.04, h.y - 0.04, h.z),
                    rot_of(it),
                    0xF6F7F9,
                );
                let look = JerseyLook {
                    body: 0x101820,
                    trim: 0x2D7DD2,
                    second: 0x2D7DD2,
                };
                let mut j = it.clone();
                j.size = it.size * Vec2::new(0.72, 0.72);
                j.centre = it.centre + n * (it.depth + 0.002) - Vec3::Y * 0.02;
                jersey_mesh(&mut paint, &j, &look);
            }
            ItemKind::PictureLight => {
                let (c, h, _) = it.obb();
                metal.cuboid(c, h, rot_of(it), 0x2C2E33);
                glow.quad(
                    it.corners(0.0).map(|p| p - Vec3::Y * 0.021 + n * 0.0),
                    Vec3::NEG_Y,
                    None,
                    Some(0xFFF4DC),
                );
                let q = it.corners(0.0);
                let down = [
                    q[0] - Vec3::Y * 0.02 + n * it.depth,
                    q[1] - Vec3::Y * 0.02 + n * it.depth,
                    q[1] - Vec3::Y * 0.02 + n * 0.005,
                    q[0] - Vec3::Y * 0.02 + n * 0.005,
                ];
                glow.quad(down, Vec3::NEG_Y, None, Some(0xFFF4DC));
            }
            ItemKind::Mat => {
                let c = it.centre + Vec3::Y * 0.002;
                paint.cuboid(
                    c,
                    Vec3::new(it.size.x * 0.5, 0.002, it.size.y * 0.5),
                    Quat::IDENTITY,
                    0x3B3F46,
                );
            }
            ItemKind::OilSpot => {
                paint.disc(
                    it.centre + Vec3::Y * 0.0008,
                    Vec3::Y,
                    it.size.x * 0.5,
                    12,
                    0x4A4640,
                );
            }
            ItemKind::Bin => {
                let c = it.centre + Vec3::Y * it.height * 0.5;
                paint.cuboid(
                    c,
                    Vec3::new(it.size.x * 0.5, it.height * 0.5, it.size.y * 0.5),
                    Quat::IDENTITY,
                    0x3D6F95,
                );
                for k in 0..3 {
                    metal.cuboid(
                        c + Vec3::new(-0.1 + k as f32 * 0.1, it.height * 0.5 + 0.02, 0.0),
                        Vec3::new(0.03, 0.02, 0.05),
                        Quat::from_rotation_y(k as f32),
                        0xA2A7AC,
                    );
                }
            }
            ItemKind::Plant => {
                let c = it.centre;
                paint.tube(c, c + Vec3::Y * 0.32, 0.17, 0xB5653D);
                paint.disc(c + Vec3::Y * 0.3, Vec3::Y, 0.16, 10, 0x4A3528);
                for k in 0..9 {
                    let a = k as f32 / 9.0 * TAU;
                    let tip =
                        c + Vec3::new(a.cos() * 0.3, 0.62 + (k % 3) as f32 * 0.11, a.sin() * 0.3);
                    let root = c + Vec3::Y * 0.3;
                    let side = Vec3::new(-a.sin(), 0.0, a.cos()) * 0.06;
                    let mid = (root + tip) * 0.5 + Vec3::Y * 0.08;
                    let up = (tip - root).cross(side).normalize_or(Vec3::Y);
                    let up = if up.y < 0.0 { -up } else { up };
                    paint.poly(&[root, mid - side, tip, mid + side], up, 0x4F7942);
                    paint.poly(&[root, mid + side, tip, mid - side], -up, 0x3F6A32);
                }
            }
        }
    }
    let mut m = Model {
        copyright: crate::COPYRIGHT.into(),
        generator: crate::GENERATOR.into(),
        ..Default::default()
    };
    let root = m.add(Node::new("decor", None, Vec3::ZERO));
    for (name, mesh) in MATERIALS
        .iter()
        .zip([poster, photo, paint, metal, glow, logo])
    {
        if mesh.s.indices.is_empty() {
            continue;
        }
        let (metallic, roughness, emissive) = match *name {
            "decor_metal" => (0.7, 0.35, [0.0; 3]),
            "decor_glow" => (0.0, 0.4, [6.0, 5.6, 4.8]),
            "decor_photo" => (0.0, 0.55, [0.0; 3]),
            // The same as the wall it hangs on, so the logos sit seamlessly.
            "decor_logo" => (0.0, 0.88, [0.0; 3]),
            _ => (0.0, 0.8, [0.0; 3]),
        };
        let material = m.material_or_add(Material {
            name: (*name).into(),
            color: [1.0; 4],
            metallic,
            roughness,
            emissive,
        });
        m.nodes[root].primitives.push(Primitive {
            material,
            positions: mesh.s.positions.iter().map(|p| p.to_array()).collect(),
            normals: mesh.s.normals.iter().map(|n| n.to_array()).collect(),
            colors: mesh.s.colours(),
            uvs: mesh.s.uv_list(),
            indices: mesh.s.indices,
            uvs_b: Vec::new(),
            targets: Vec::new(),
        });
    }
    m
}

fn rot_of(it: &Item) -> Quat {
    let (_, _, ax) = it.obb();
    Quat::from_mat3(&glam::Mat3::from_cols(ax[0], ax[1], ax[2]))
}

/// A jersey on a hanger, flat against the wall: the body, the sleeves,
/// the design's band, the hanger.
fn jersey_mesh(m: &mut Mesh, it: &Item, look: &JerseyLook) {
    let n = it.wall.map_or(Vec3::Z, Wall::normal);
    let a = it.wall.map_or(Vec3::X, Wall::across);
    let c = it.centre + n * it.depth;
    let (w, h) = (it.size.x, it.size.y);
    let p = |x: f32, y: f32| c + a * x * w + Vec3::Y * y * h;
    // The body.
    m.poly(
        &[
            p(-0.3, -0.5),
            p(0.3, -0.5),
            p(0.3, 0.32),
            p(0.12, 0.44),
            p(-0.12, 0.44),
            p(-0.3, 0.32),
        ],
        n,
        look.body,
    );
    // The sleeves.
    for s in [-1.0f32, 1.0] {
        let q = [
            p(s * 0.3, 0.32),
            p(s * 0.5, 0.1),
            p(s * 0.38, 0.0),
            p(s * 0.3, 0.12),
        ];
        let q = if s < 0.0 { [q[0], q[3], q[2], q[1]] } else { q };
        m.poly(&q.map(|v| v + n * 0.001), n, look.second);
    }
    // The design's band and the collar.
    m.poly(
        &[p(-0.3, -0.05), p(0.3, -0.05), p(0.3, 0.05), p(-0.3, 0.05)].map(|v| v + n * 0.002),
        n,
        look.trim,
    );
    m.poly(
        &[p(-0.12, 0.44), p(0.12, 0.44), p(0.0, 0.36)].map(|v| v + n * 0.002),
        n,
        look.trim,
    );
    // The hanger's hook.
    m.tube(
        p(0.0, 0.44) + n * 0.003,
        p(0.0, 0.56) + n * 0.003,
        0.004,
        0xA2A7AC,
    );
}

/// Triangles of a model (the budget).
pub fn triangles(m: &Model) -> usize {
    m.triangles()
}

/// The draw calls of the decoration (one per primitive).
pub fn draws(m: &Model) -> usize {
    m.nodes.iter().map(|n| n.primitives.len()).sum()
}

/// The ceiling's height (the strings stay under it).
pub const STRING_Y_MAX: f32 = CEILING_Y - 0.05;

// --- Atlases ----------------------------------------------------------

/// The rider card's colours (sRGB): the jersey, its trim, the skin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardLook {
    pub jersey: u32,
    pub trim: u32,
    pub skin: u32,
}

impl Default for CardLook {
    fn default() -> Self {
        Self {
            jersey: 0x2E6DB4,
            trim: 0xF4F1EA,
            skin: 0xD9A27E,
        }
    }
}

/// What a cell of the poster atlas shows.
#[derive(Debug, Clone, PartialEq)]
pub enum CellArt {
    Poster(PosterSpec),
    Banner,
    /// The door's sign with the rider's name.
    Sign(String),
    Sticker(usize),
    Stats,
    Map,
    Card,
    /// A pennant: the place and its colour index.
    Pennant(String, usize),
}

/// The poster atlas's cells of `plan`.
pub fn atlas_cells(plan: &Plan, input: &DecorInput) -> Vec<(Cell, CellArt)> {
    let mut out: Vec<(Cell, CellArt)> = Vec::new();
    let mut pennant = 0;
    let mut sticker = 0;
    for it in &plan.items {
        let art = match &it.kind {
            ItemKind::Poster { cell, spec } => (*cell, CellArt::Poster(spec.clone())),
            ItemKind::Banner { cell } => (*cell, CellArt::Banner),
            ItemKind::Sign { cell } => (*cell, CellArt::Sign(input.rider.clone())),
            ItemKind::Sticker { cell } => {
                sticker += 1;
                (*cell, CellArt::Sticker(sticker - 1))
            }
            ItemKind::StatsBoard { cell } => (*cell, CellArt::Stats),
            ItemKind::Map { cell } => (*cell, CellArt::Map),
            ItemKind::RiderCard { cell } => (*cell, CellArt::Card),
            ItemKind::Pennant { cell } => {
                if out.iter().any(|(c, _)| c == cell) {
                    continue;
                }
                let place = input
                    .earned
                    .worlds
                    .get(pennant)
                    .map_or_else(String::new, |w| w.place.clone());
                pennant += 1;
                (*cell, CellArt::Pennant(place, pennant - 1))
            }
            _ => continue,
        };
        if !out.iter().any(|(c, _)| *c == art.0) {
            out.push(art);
        }
    }
    out
}

/// The atlas sizes (spec 4P *Performance*): 2048 on computers, 1024 on
/// phones and *Low* graphics.
pub fn atlas_size(phone_or_low: bool) -> u32 {
    if phone_or_low { 1024 } else { 2048 }
}

/// The logo atlas (`width` x `width` * 9 / 16): the "newk it" logo in the
/// top cell, AUMER*92 SERVICE*COURSE in the bottom one, both on the wall's
/// colour. Cheap enough to draw at once (a few vector paths).
pub fn logo_atlas(width: u32) -> tiny_skia::Pixmap {
    let w = width.max(16);
    let h = (w as f32 * LOGO_ATLAS_ASPECT).round() as u32;
    let mut pm = tiny_skia::Pixmap::new(w, h).expect("an atlas");
    crate::posters::draw_newkit_logo(&mut pm, cells::newkit_logo().pixels(w));
    crate::posters::draw_aumer92_logo(&mut pm, cells::aumer_logo().pixels(w));
    pm
}

/// The poster atlas, drawn a few cells at a time ([`PosterAtlas::step`]:
/// off the frame's critical path – a task on the desktop, a few cells per
/// frame in the browser).
pub struct PosterAtlas {
    pub size: u32,
    pm: tiny_skia::Pixmap,
    cells: Vec<(Cell, CellArt)>,
    next: usize,
    input: DecorInput,
    look: CardLook,
}

impl PosterAtlas {
    pub fn new(plan: &Plan, input: &DecorInput, look: CardLook, size: u32) -> Self {
        let mut pm = tiny_skia::Pixmap::new(size, size).expect("an atlas");
        pm.fill(tiny_skia::Color::from_rgba8(0xEA, 0xE3, 0xD6, 255));
        Self {
            size,
            pm,
            cells: atlas_cells(plan, input),
            next: 0,
            input: input.clone(),
            look,
        }
    }

    pub fn cells(&self) -> usize {
        self.cells.len()
    }

    pub fn done(&self) -> bool {
        self.next >= self.cells.len()
    }

    /// Draws the next `n` cells; `true` when all are drawn.
    pub fn step(&mut self, n: usize, font: &[u8]) -> bool {
        use crate::posters as p;
        let end = (self.next + n).min(self.cells.len());
        for k in self.next..end {
            let (cell, art) = &self.cells[k];
            let (x, y, w, h) = cell.pixels(self.size);
            let e = &self.input.earned;
            let pm = match art {
                CellArt::Poster(spec) => p::render(spec, w, h, font),
                CellArt::Banner => p::render(&PosterSpec::new(Template::Banner, 0, 0), w, h, font),
                CellArt::Sign(name) => p::render(
                    &PosterSpec::new(Template::WorkshopSign, (self.input.seed % 3) as u8, 0)
                        .with_place(name, 2026),
                    w,
                    h,
                    font,
                ),
                CellArt::Sticker(k) => p::render_sticker(*k, w, h, font),
                CellArt::Stats => p::render_stats(
                    e.week_km,
                    e.week_climb_m,
                    e.last_ride.as_ref().map(|(a, b)| (a.as_str(), b.as_str())),
                    e.total_km,
                    w,
                    h,
                    font,
                ),
                CellArt::Map => p::render_map(
                    &e.places
                        .iter()
                        .map(|q| (q.lat, q.lon, q.label.clone()))
                        .collect::<Vec<_>>(),
                    w,
                    h,
                    font,
                ),
                CellArt::Card => p::render_card(
                    &self.input.rider,
                    self.look.jersey,
                    self.look.trim,
                    self.look.skin,
                    w,
                    h,
                    font,
                ),
                CellArt::Pennant(place, k) => p::render_pennant(place, *k, w, h, font),
            };
            self.pm.draw_pixmap(
                x as i32,
                y as i32,
                pm.as_ref(),
                &tiny_skia::PixmapPaint::default(),
                tiny_skia::Transform::identity(),
                None,
            );
        }
        self.next = end;
        self.done()
    }

    /// The atlas's RGBA bytes (opaque).
    pub fn rgba(&self) -> &[u8] {
        self.pm.data()
    }

    pub fn pixmap(&self) -> &tiny_skia::Pixmap {
        &self.pm
    }
}

/// A photo's thumbnail (RGBA, opaque).
#[derive(Debug, Clone, PartialEq)]
pub struct Thumb {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// The photo atlas: each photo of the wall in its 16 : 9 cell, a white
/// border and its caption (the place and the date) printed under it.
pub struct PhotoAtlas {
    pub size: u32,
    pm: tiny_skia::Pixmap,
    cells: Vec<(Cell, usize)>,
    next: usize,
}

impl PhotoAtlas {
    pub fn new(plan: &Plan, size: u32) -> Self {
        let mut pm = tiny_skia::Pixmap::new(size, size).expect("an atlas");
        pm.fill(tiny_skia::Color::from_rgba8(0xF4, 0xF1, 0xEA, 255));
        Self {
            size,
            pm,
            cells: plan.photo_cells(),
            next: 0,
        }
    }

    pub fn done(&self) -> bool {
        self.next >= self.cells.len()
    }

    /// Draws the next `n` photos (`thumbs[i]` the pixels of photo `i`,
    /// `None`: a plain card until it comes; `captions[i]` its caption).
    pub fn step(
        &mut self,
        n: usize,
        thumbs: &[Option<Thumb>],
        captions: &[String],
        font: &[u8],
    ) -> bool {
        let end = (self.next + n).min(self.cells.len());
        for k in self.next..end {
            let (cell, i) = self.cells[k];
            let (x, y, w, h) = cell.pixels(self.size);
            let pm = photo_cell(
                thumbs.get(i).and_then(Option::as_ref),
                captions.get(i).map_or("", String::as_str),
                w,
                h,
                font,
            );
            self.pm.draw_pixmap(
                x as i32,
                y as i32,
                pm.as_ref(),
                &tiny_skia::PixmapPaint::default(),
                tiny_skia::Transform::identity(),
                None,
            );
        }
        self.next = end;
        self.done()
    }

    pub fn rgba(&self) -> &[u8] {
        self.pm.data()
    }

    pub fn pixmap(&self) -> &tiny_skia::Pixmap {
        &self.pm
    }
}

/// One photo's cell: a white border, the photo filling the rest (cut to
/// fit), the caption in the bottom strip.
pub fn photo_cell(
    thumb: Option<&Thumb>,
    caption: &str,
    w: u32,
    h: u32,
    font: &[u8],
) -> tiny_skia::Pixmap {
    use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Rect, Transform};
    let mut pm = Pixmap::new(w.max(1), h.max(1)).expect("a cell");
    pm.fill(tiny_skia::Color::from_rgba8(0xF7, 0xF5, 0xEF, 255));
    let border = (w as f32 * 0.03).max(2.0);
    let strip = h as f32 * 0.16;
    let inner = Rect::from_xywh(
        border,
        border,
        w as f32 - 2.0 * border,
        h as f32 - border - strip,
    );
    if let (Some(t), Some(r)) = (thumb, inner) {
        let src = tiny_skia::IntSize::from_wh(t.w.max(1), t.h.max(1))
            .and_then(|s| Pixmap::from_vec(t.rgba.clone(), s));
        if let Some(src) = src {
            // Cover the inner rectangle (cut the longer side).
            let s = (r.width() / t.w as f32).max(r.height() / t.h as f32);
            let ox = r.x() + (r.width() - t.w as f32 * s) * 0.5;
            let oy = r.y() + (r.height() - t.h as f32 * s) * 0.5;
            let mut clip = tiny_skia::Mask::new(pm.width(), pm.height()).expect("a mask");
            clip.fill_path(
                &tiny_skia::PathBuilder::from_rect(r),
                tiny_skia::FillRule::Winding,
                false,
                Transform::identity(),
            );
            let paint = PixmapPaint {
                quality: FilterQuality::Bilinear,
                ..PixmapPaint::default()
            };
            pm.draw_pixmap(
                0,
                0,
                src.as_ref(),
                &paint,
                Transform::from_row(s, 0.0, 0.0, s, ox, oy),
                Some(&clip),
            );
        }
    } else if let Some(r) = inner {
        let mut p = tiny_skia::Paint::default();
        p.set_color(tiny_skia::Color::from_rgba8(0xB8, 0xC4, 0xCC, 255));
        pm.fill_rect(r, &p, Transform::identity(), None);
    }
    // The caption (centred in the strip).
    let size = strip / w as f32 * 0.62;
    let baseline = (h as f32 - strip * 0.3) / w as f32;
    if let Some(path) = crate::posters::text_line(font, caption, 0.5, baseline, size, 0.9) {
        let mut p = tiny_skia::Paint::default();
        p.set_color(tiny_skia::Color::from_rgba8(0x2C, 0x2E, 0x33, 255));
        p.anti_alias = true;
        pm.fill_path(
            &path,
            &p,
            tiny_skia::FillRule::Winding,
            Transform::from_scale(w as f32, w as f32),
            None,
        );
    }
    pm
}

/// A pixel hash of an atlas (FNV-1a over its bytes, quantised to 4 bits a
/// channel so that SIMD rounding of a level does not change it): the same
/// seed draws the same atlas on the desktop and in the browser.
pub fn atlas_hash(rgba: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in rgba {
        h ^= (*b >> 4) as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}
