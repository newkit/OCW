//! The road vehicles' meshes for `vehicle.wesl` (spec 14 Phase 18, 18E T7
//! and *Materials*; realism plan TX30): the parts of a model file merged
//! into one mesh, each vertex with what the shader makes its material of –
//! its role ([`Role`]), its place on the vehicle's picture sheet
//! ([`super::sheet`]: laid on along the axis its face looks to; wheels,
//! lamps and plates have cells of their own) and its height over the ground
//! (dirt). The files stay as they are: they have flat faces and no picture
//! coordinates.
//!
//! **Rounded in the light:** the files' faces are flat. Everything gets the
//! mean normal of the faces that meet at less than [`CREASE_DEG`], so a car's
//! shoulders and its curved windows are round and a lorry's box keeps its
//! edges; flat window panes bulge a little ([`PANE_BULGE`]). A motorbike and
//! its rider are round all over, clothes and visor too
//! ([`Builder::all_round`]). Bright sky then runs over a body as it
//! does over a real one.

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use super::lamps::Role;
use super::look::VehicleModel;
use super::sheet::{self, Sheet, View, common};

/// The height a vertex colour's alpha of 1 stands for (m; `vehicle.wesl`).
pub const HEIGHT_M: f32 = 4.0;
/// Faces that meet at less than this (°) are shaded as one round surface.
pub const CREASE_DEG: f32 = 50.0;
/// The parts of a motorbike rider's kit, by the slots of the file: the
/// shader gives each its colour and cloth by the vehicle's seed (the place
/// in this list, in a vertex's code instead of the dirt; `vehicle.wesl`).
pub const KIT: [&str; 7] = [
    "jersey",
    "accent",
    "shorts",
    "helmet",
    "helmet_detail",
    "glove",
    "shoe",
];
/// How far a window's normals lean out at its edge.
pub const PANE_BULGE: f32 = 0.09;

/// A vertex's uv.x: its role, its layer of the sheets, how dirty (0 – 15).
pub fn code(role: Role, layer: usize, dirt: u32) -> f32 {
    (role as u32 + 16 * layer as u32 + 256 * dirt.min(15)) as f32
}

/// What a code says (tests; the twin of the shader's).
pub fn decode(code: f32) -> (u32, usize, u32) {
    let c = (code + 0.5) as u32;
    (c & 15, (c >> 4 & 15) as usize, c >> 8)
}

/// How a model's parts are dressed.
#[derive(Clone, Copy)]
pub struct Dress<'a> {
    id: VehicleModel,
    sheet: &'a Sheet,
    trailer_sheet: &'a Sheet,
    kingpin: Vec3,
    shade: f32,
    /// This part is on the trailer (its places are about the kingpin).
    on_trailer: bool,
    /// The far model: one mesh, its lamps and plates without pictures.
    far: bool,
    /// The wheel's picture ([`common::WHEELS`]) and its tyre's radius.
    wheel: Option<(usize, f32)>,
}

impl<'a> Dress<'a> {
    pub fn new(id: VehicleModel, sheets: &'a [Sheet], shade: f32, kingpin: Option<Vec3>) -> Self {
        let layer = VehicleModel::ALL.iter().position(|m| *m == id);
        let of = |l: usize| {
            sheets
                .iter()
                .find(|s| s.layer == l)
                .expect("every model has its sheet")
        };
        Self {
            id,
            sheet: of(layer.unwrap_or(0)),
            trailer_sheet: of(sheet::TRAILER),
            kingpin: kingpin.unwrap_or(Vec3::ZERO),
            shade,
            on_trailer: false,
            far: false,
            wheel: None,
        }
    }

    pub fn far(mut self) -> Self {
        self.far = true;
        self
    }

    pub fn trailer(mut self) -> Self {
        self.on_trailer = true;
        self
    }

    pub fn wheel(mut self, radius: f32) -> Self {
        let picture = match self.id {
            VehicleModel::Hatchback
            | VehicleModel::Saloon
            | VehicleModel::Suv
            | VehicleModel::Van => 0,
            VehicleModel::RigidLorry | VehicleModel::ArticulatedLorry | VehicleModel::Bus => 1,
            VehicleModel::Tractor => 2,
            VehicleModel::Motorbike => 3,
        };
        self.wheel = Some((picture, radius));
        self
    }

    /// How dirty the model gets (0 – 15).
    fn dirt(&self) -> u32 {
        match self.id {
            VehicleModel::Hatchback | VehicleModel::Saloon | VehicleModel::Suv => 5,
            VehicleModel::Van => 7,
            VehicleModel::RigidLorry | VehicleModel::ArticulatedLorry => 8,
            VehicleModel::Bus => 4,
            VehicleModel::Motorbike => 2,
            VehicleModel::Tractor => 9,
        }
    }
}

/// A merged mesh under construction.
#[derive(Default)]
pub struct Builder {
    pub pos: Vec<[f32; 3]>,
    pub nor: Vec<[f32; 3]>,
    pub col: Vec<[f32; 4]>,
    pub uv: Vec<[f32; 2]>,
    pub uv_b: Vec<[f32; 2]>,
    pub idx: Vec<u32>,
    /// Every part is round where its faces meet flat enough (a motorbike:
    /// pipes, limbs, a visor), not only paint and tyres.
    pub all_round: bool,
}

/// The middle of the undrawn cell.
fn blank() -> [f32; 2] {
    sheet::in_cell(common::BLANK, 0.5, 0.5)
}

impl Builder {
    /// Adds a part of the file, moved by `xf`; its places in the model are
    /// `offset` further (parts that turn or slide are about their own).
    pub fn add(
        &mut self,
        p: &ocw_assets::model::Primitive,
        mat: &ocw_assets::model::Material,
        xf: bevy::math::Affine3A,
        offset: Vec3,
        d: &Dress,
    ) {
        let base = self.pos.len() as u32;
        let paint_slot = d.id.paint_slot();
        let painted = mat.name == paint_slot;
        let motorbike = d.id == VehicleModel::Motorbike;
        self.all_round |= motorbike;
        let kit = KIT.iter().position(|s| motorbike && *s == mat.name);
        let at: Vec<Vec3> = p
            .positions
            .iter()
            .map(|v| xf.transform_point3(Vec3::from(*v)))
            .collect();
        let normals: Vec<Vec3> = (0..at.len())
            .map(|i| {
                p.normals.get(i).map_or(Vec3::Y, |n| {
                    xf.transform_vector3(Vec3::from(*n)).normalize_or_zero()
                })
            })
            .collect();
        let extent = |keep: &dyn Fn(Vec3) -> bool| {
            at.iter().filter(|q| keep(**q)).fold(
                (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
                |(l, h), q| (l.min(*q), h.max(*q)),
            )
        };
        for (i, (&w, &n)) in at.iter().zip(&normals).enumerate() {
            self.pos.push(w.to_array());
            self.nor.push(n.to_array());
            let vc = p
                .colors
                .get(i)
                .map_or([1.0; 4], |c| ocw_assets::model::shaded(*c, d.shade));
            let height = ((w.y + offset.y) / HEIGHT_M).clamp(0.0, 1.0);
            let c = if painted {
                // The tag gives the colour; the vertex keeps the shading.
                let s = (vc[0] + vc[1] + vc[2]) / 3.0;
                let m = (mat.color[0] + mat.color[1] + mat.color[2]) / 3.0;
                let k = if m > 0.02 { (s / m).min(1.5) } else { s };
                [k, k, k, height]
            } else {
                [
                    vc[0] * mat.color[0],
                    vc[1] * mat.color[1],
                    vc[2] * mat.color[2],
                    height,
                ]
            };
            self.col.push(c);
            let mut role = Role::of(&mat.name, w.x, paint_slot, d.id == VehicleModel::Bus);
            // A tractor's rims are painted, not bare metal.
            let painted_rim = role == Role::Rim && d.id == VehicleModel::Tractor;
            // Where on which sheet.
            let model = w + offset;
            let mut dirt = d.dirt();
            let (layer, place) = match role {
                Role::Fixed if kit.is_some() => {
                    dirt = kit.unwrap_or(0) as u32;
                    let v = View::of(n.to_array(), false);
                    (d.sheet.layer, d.sheet.uv(v, model.to_array()))
                }
                Role::Fixed => (sheet::COMMON, blank()),
                // (Its spokes are there: nothing is drawn on them.)
                Role::Rim if motorbike => (sheet::COMMON, blank()),
                Role::Tyre | Role::Rim => {
                    dirt = (dirt + 3).min(15);
                    if painted_rim {
                        role = Role::Coat;
                    }
                    let place = d
                        .wheel
                        .map_or_else(blank, |k| wheel_place(k, &at, &normals, i));
                    (sheet::COMMON, place)
                }
                Role::Head | Role::Brake | Role::IndicatorLeft | Role::IndicatorRight => {
                    let cell = match role {
                        Role::Head => common::LENS_HEAD,
                        Role::Brake => common::LENS_REAR,
                        _ => common::LENS_INDICATOR,
                    };
                    if d.far {
                        (sheet::COMMON, blank())
                    } else {
                        let (lo, hi) = extent(&|_| true);
                        let s = (hi - lo).max(Vec3::splat(1e-4));
                        let mut t = (w - lo) / s;
                        if motorbike && role == Role::Head {
                            // One round lamp: the picture's first of two.
                            t = Vec3::new(0.06 + 0.43 * t.x, 0.07 + 0.86 * t.y, 0.0);
                        }
                        (sheet::COMMON, sheet::in_cell(cell, t.x, t.y))
                    }
                }
                Role::Plate => {
                    // A model's plates are one part: the front's and the
                    // rear's by their place.
                    let front = model.z < 0.0 && !d.on_trailer;
                    // Written on its outer face only.
                    let outer = if front { n.z < -0.5 } else { n.z > 0.5 };
                    let (lo, hi) = extent(&|q| (q.z + offset.z < 0.0 && !d.on_trailer) == front);
                    let s = (hi - lo).max(Vec3::splat(1e-4));
                    let across = (w.x - lo.x) / s.x;
                    let up = (w.y - lo.y) / s.y;
                    let cell = if s.x < 3.0 * s.y {
                        common::PLATE_TWO
                    } else {
                        common::PLATE
                    };
                    // Read from in front of the vehicle, −x is at the right.
                    let across = if front { 1.0 - across } else { across };
                    if outer {
                        (sheet::COMMON, sheet::in_cell(cell, across, up))
                    } else {
                        role = Role::Fixed;
                        (sheet::COMMON, blank())
                    }
                }
                Role::Sign => {
                    // Each side's sign by itself, read from its outside.
                    let along = |n: Vec3| [n.z < -0.5, n.x > 0.5, n.x < -0.5, n.z > 0.5];
                    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
                    for (q, _) in at.iter().zip(&normals).filter(|q| along(*q.1) == along(n)) {
                        (lo, hi) = (lo.min(*q), hi.max(*q));
                    }
                    let t = (w - lo) / (hi - lo).max(Vec3::splat(1e-4));
                    let across = match along(n) {
                        [true, ..] => 1.0 - t.x,
                        [_, true, ..] => 1.0 - t.z,
                        [_, _, true, _] => t.z,
                        _ => t.x,
                    };
                    if d.far {
                        role = Role::Trim;
                        (sheet::COMMON, blank())
                    } else {
                        (sheet::COMMON, sheet::in_cell(common::SIGN, across, t.y))
                    }
                }
                _ => {
                    let (s, q) = if d.on_trailer {
                        (d.trailer_sheet, w)
                    } else if role == Role::Cargo && d.id == VehicleModel::ArticulatedLorry {
                        (d.trailer_sheet, model - d.kingpin)
                    } else {
                        (d.sheet, model)
                    };
                    let glass = matches!(role, Role::Glass | Role::Interior);
                    let v = s.view_at(n.to_array(), glass, q.to_array());
                    (s.layer, s.uv(v, q.to_array()))
                }
            };
            self.uv
                .push([code(role, layer, dirt), mat.roughness.clamp(0.04, 1.0)]);
            self.uv_b.push(place);
        }
        self.idx.extend(p.indices.iter().map(|i| i + base));
    }

    pub fn quad(&mut self, corners: [Vec3; 4], n: Vec3, role: Role, colour: [f32; 4], rough: f32) {
        self.quad_on(corners, n, role, sheet::COMMON, blank(), colour, rough);
    }

    #[allow(clippy::too_many_arguments)]
    fn quad_on(
        &mut self,
        corners: [Vec3; 4],
        n: Vec3,
        role: Role,
        layer: usize,
        place: [f32; 2],
        colour: [f32; 4],
        rough: f32,
    ) {
        let base = self.pos.len() as u32;
        for c in corners {
            self.pos.push(c.to_array());
            self.nor.push(n.to_array());
            let height = (c.y / HEIGHT_M).clamp(0.0, 1.0);
            self.col.push([colour[0], colour[1], colour[2], height]);
            self.uv.push([code(role, layer, 4), rough]);
            self.uv_b.push(place);
        }
        self.idx
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    fn role(&self, i: usize) -> u32 {
        decode(self.uv[i][0]).0
    }

    /// The normals the light sees ([`CREASE_DEG`], [`PANE_BULGE`]).
    fn round(&mut self) {
        let all = self.all_round;
        let joins = |r: u32| all || r != Role::Fixed as u32;
        let is_glass =
            |r: u32| !all && [Role::Glass, Role::Interior].iter().any(|k| *k as u32 == r);
        let key = |p: [f32; 3]| p.map(|c| (c * 2000.0).round() as i32);
        let way = |n: Vec3| n.to_array().map(|c| (c * 50.0).round() as i32);
        let flat: Vec<Vec3> = self.nor.iter().map(|n| Vec3::from(*n)).collect();
        // The faces at a place, by their area.
        let mut faces: HashMap<(u32, [i32; 3]), Vec<Vec3>> = HashMap::new();
        for t in self.idx.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(self.pos[t[k] as usize]));
            let area = 0.5 * (b - a).cross(c - a).length();
            for &i in t {
                let r = self.role(i as usize);
                if joins(r) {
                    faces
                        .entry((r, key(self.pos[i as usize])))
                        .or_default()
                        .push(flat[i as usize] * area);
                }
            }
        }
        let crease = CREASE_DEG.to_radians().cos();
        let mean = |i: usize, r: u32| {
            faces
                .get(&(r, key(self.pos[i])))
                .into_iter()
                .flatten()
                .filter(|f| f.normalize_or_zero().dot(flat[i]) > crease)
                .sum::<Vec3>()
                .normalize_or(flat[i])
        };
        // The middle and the reach of a pane: what faces the same way; and
        // whether it is one of a curved window's.
        let mut panes: HashMap<[i32; 3], (Vec3, Vec3, bool)> = HashMap::new();
        for (i, p) in self.pos.iter().enumerate() {
            let r = self.role(i);
            if is_glass(r) {
                let e = panes.entry(way(flat[i])).or_insert((
                    Vec3::splat(f32::MAX),
                    Vec3::splat(f32::MIN),
                    false,
                ));
                e.0 = e.0.min(Vec3::from(*p));
                e.1 = e.1.max(Vec3::from(*p));
                e.2 |= mean(i, r).dot(flat[i]) < 0.9999;
            }
        }
        let out: Vec<[f32; 3]> = flat
            .iter()
            .enumerate()
            .map(|(i, &n)| {
                let r = self.role(i);
                if !joins(r) {
                    return n;
                }
                match panes.get(&way(n)) {
                    Some((lo, hi, false)) if is_glass(r) => {
                        let half = (0.5 * (*hi - *lo)).max(Vec3::splat(0.05));
                        (n + PANE_BULGE * (Vec3::from(self.pos[i]) - 0.5 * (*lo + *hi)) / half)
                            .normalize_or(n)
                    }
                    _ => mean(i, r),
                }
            })
            .map(|n| n.to_array())
            .collect();
        self.nor = out;
    }

    pub fn mesh(mut self) -> Mesh {
        self.round();
        let mut m = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.pos);
        m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.nor);
        m.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.col);
        m.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uv);
        m.insert_attribute(Mesh::ATTRIBUTE_UV_1, self.uv_b);
        m.insert_indices(Indices::U32(self.idx));
        m
    }
}

/// Where vertex `i` of a wheel about its axle (along x), its tyre's radius
/// `r`, is on the common layer: its side on picture `k`, its outer band on a tread, a whole one a
/// face.
fn wheel_place((k, r): (usize, f32), at: &[Vec3], normals: &[Vec3], i: usize) -> [f32; 2] {
    let (w, n) = (at[i], normals[i]);
    if n.x.abs() > 0.3 {
        return sheet::in_cell(common::WHEELS[k], 0.5 + 0.5 * w.z / r, 0.5 + 0.5 * w.y / r);
    }
    // (A tractor's lugs are in its shape.)
    if k == 2 {
        return blank();
    }
    let turn = (w.y.atan2(w.z) - n.y.atan2(n.z) + 3.0 * std::f32::consts::PI)
        .rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI;
    let (lo, hi) = at
        .iter()
        .fold((f32::MAX, f32::MIN), |(l, h), q| (l.min(q.x), h.max(q.x)));
    let across = (w.x - lo) / (hi - lo).max(1e-3);
    sheet::in_cell(common::TREAD, across, if turn > 0.0 { 1.0 } else { 0.0 })
}

/// An axis box (lo, hi) as six faces, counter-clockwise from outside.
fn add_box(
    b: &mut Builder,
    lo: Vec3,
    hi: Vec3,
    role: Role,
    (layer, place): (usize, [f32; 2]),
    colour: [f32; 4],
) {
    let c = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
    let (a, h) = (lo, hi);
    let faces = [
        // −Z (front), +Z (back), −X, +X, +Y, −Y.
        (
            [
                c(h.x, a.y, a.z),
                c(a.x, a.y, a.z),
                c(a.x, h.y, a.z),
                c(h.x, h.y, a.z),
            ],
            Vec3::NEG_Z,
        ),
        (
            [
                c(a.x, a.y, h.z),
                c(h.x, a.y, h.z),
                c(h.x, h.y, h.z),
                c(a.x, h.y, h.z),
            ],
            Vec3::Z,
        ),
        (
            [
                c(a.x, a.y, a.z),
                c(a.x, a.y, h.z),
                c(a.x, h.y, h.z),
                c(a.x, h.y, a.z),
            ],
            Vec3::NEG_X,
        ),
        (
            [
                c(h.x, a.y, h.z),
                c(h.x, a.y, a.z),
                c(h.x, h.y, a.z),
                c(h.x, h.y, h.z),
            ],
            Vec3::X,
        ),
        (
            [
                c(a.x, h.y, a.z),
                c(a.x, h.y, h.z),
                c(h.x, h.y, h.z),
                c(h.x, h.y, a.z),
            ],
            Vec3::Y,
        ),
        (
            [
                c(a.x, a.y, h.z),
                c(a.x, a.y, a.z),
                c(h.x, a.y, a.z),
                c(h.x, a.y, h.z),
            ],
            Vec3::NEG_Y,
        ),
    ];
    for (q, n) in faces {
        b.quad_on(q, n, role, layer, place, colour, 0.5);
    }
}

/// The far impostor: a painted box in the model's bounds with dark
/// windows, its headlamps at the front and its lamps at the back.
pub fn box_mesh(lo: Vec3, hi: Vec3, id: VehicleModel) -> Mesh {
    let mut b = Builder::default();
    let wheel = 0.25f32.min((hi.y - lo.y) * 0.2);
    let own = VehicleModel::ALL.iter().position(|m| *m == id);
    // A lorry's box begins behind its cab, in the colour it has near.
    let cargo = match id {
        VehicleModel::RigidLorry => Some((-1.45, own.unwrap_or(0))),
        VehicleModel::ArticulatedLorry => Some((0.0, sheet::TRAILER)),
        _ => None,
    };
    let undrawn = (sheet::COMMON, blank());
    let mut painted = hi;
    if let Some((z, layer)) = cargo {
        // (Nothing is drawn in the middle of their views from above.)
        let [u, v, w, h] = View::Top.cell();
        add_box(
            &mut b,
            Vec3::new(lo.x, lo.y + wheel + 0.5, z),
            hi,
            Role::Cargo,
            (layer, [u + 0.5 * w, v + 0.5 * h]),
            [1.0; 4],
        );
        painted = Vec3::new(hi.x, lo.y + 0.82 * (hi.y - lo.y), z - 0.1);
    }
    add_box(
        &mut b,
        Vec3::new(lo.x, lo.y + wheel, lo.z),
        painted,
        Role::Paint,
        undrawn,
        [0.9, 0.9, 0.9, 1.0],
    );
    // A dark band of windows on top (not on lorries' boxes).
    if cargo.is_none() {
        let y0 = lo.y + (hi.y - lo.y) * 0.62;
        add_box(
            &mut b,
            Vec3::new(lo.x - 0.01, y0, lo.z + (hi.z - lo.z) * 0.2),
            Vec3::new(hi.x + 0.01, hi.y - 0.08, hi.z - (hi.z - lo.z) * 0.12),
            Role::Fixed,
            undrawn,
            [0.04, 0.05, 0.06, 1.0],
        );
    }
    // Lamps: two at each end.
    let y = lo.y + wheel + 0.35;
    let w = (hi.x - lo.x) * 0.5;
    for side in [-1.0f32, 1.0] {
        let x = side * w * 0.72;
        let q = |z: f32, d: f32| {
            [
                Vec3::new(x - 0.15 * d, y - 0.08, z),
                Vec3::new(x + 0.15 * d, y - 0.08, z),
                Vec3::new(x + 0.15 * d, y + 0.08, z),
                Vec3::new(x - 0.15 * d, y + 0.08, z),
            ]
        };
        b.quad(
            q(lo.z - 0.02, -1.0),
            Vec3::NEG_Z,
            Role::Head,
            [0.9, 0.9, 0.85, 1.0],
            0.2,
        );
        b.quad(
            q(hi.z + 0.02, 1.0),
            Vec3::Z,
            Role::Brake,
            [0.5, 0.05, 0.03, 1.0],
            0.2,
        );
    }
    b.mesh()
}

/// Cones of light ahead of the headlamps (−Z): rings from the lamp to
/// `length`, the brightness in the vertex colour fading to nothing.
pub fn cone_mesh(lamps: &[Vec3], length: f32, radius: f32) -> Mesh {
    let mut b = Builder::default();
    const SEG: u32 = 10;
    for &at in lamps {
        let base = b.pos.len() as u32;
        for ring in 0..3u32 {
            let t = ring as f32 / 2.0;
            let r = 0.08 + radius * t;
            let z = at.z - length * t;
            let y = at.y - 0.5 * t;
            let k = (1.0 - t).powi(2) * 0.6;
            for s in 0..SEG {
                let a = s as f32 / SEG as f32 * std::f32::consts::TAU;
                b.pos.push([at.x + r * a.cos(), y + r * 0.5 * a.sin(), z]);
                b.nor.push([0.0, 1.0, 0.0]);
                b.col.push([k, k * 0.95, k * 0.85, 1.0]);
                b.uv.push([0.0, 0.0]);
                b.uv_b.push([0.0, 0.0]);
            }
        }
        for ring in 0..2u32 {
            for s in 0..SEG {
                let i0 = base + ring * SEG + s;
                let i1 = base + ring * SEG + (s + 1) % SEG;
                let j0 = i0 + SEG;
                let j1 = i1 + SEG;
                b.idx.extend([i0, j0, j1, i0, j1, i1]);
            }
        }
    }
    b.mesh()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_keeps_what_it_is_made_of() {
        for role in [Role::Fixed, Role::Paint, Role::Coat] {
            for layer in [0, sheet::TRAILER, sheet::COMMON] {
                for dirt in [0, 7, 15] {
                    assert_eq!(decode(code(role, layer, dirt)), (role as u32, layer, dirt));
                }
            }
        }
        const { assert!(sheet::LAYERS <= 16) };
    }

    /// Every slot of every model file has a material of its own, but the
    /// motorbike's rider, whose kit is one of its own ([`KIT`]).
    #[test]
    fn every_slot_of_every_model_has_its_material() {
        for id in VehicleModel::ALL {
            let model = ocw_assets::shipped::model(id.id());
            for m in &model.materials {
                let role = Role::of(&m.name, -1.0, id.paint_slot(), id == VehicleModel::Bus);
                let plain = KIT.contains(&m.name.as_str()) || m.name == "reflector";
                assert_eq!(role == Role::Fixed, plain, "{id:?}: {}", m.name);
            }
        }
    }

    /// A curved window is round across its facets, a flat one bulges.
    #[test]
    fn curved_windows_join_and_flat_ones_bulge() {
        let (x, z) = (Vec3::X, Vec3::Z);
        let mut b = Builder::default();
        b.quad(
            [-x, -x + z, z, Vec3::ZERO],
            Vec3::Y,
            Role::Glass,
            [1.0; 4],
            0.1,
        );
        b.round();
        assert!(Vec3::from(b.nor[0]).x < -0.02, "leans out: {:?}", b.nor[0]);
        let (s, c) = 12f32.to_radians().sin_cos();
        let (n, e) = (Vec3::new(s, c, 0.0), Vec3::new(c, -s, 0.0));
        let mut b = Builder::default();
        b.quad(
            [-x, -x + z, z, Vec3::ZERO],
            Vec3::Y,
            Role::Glass,
            [1.0; 4],
            0.1,
        );
        b.quad([Vec3::ZERO, z, z + e, e], n, Role::Glass, [1.0; 4], 0.1);
        b.round();
        assert!((Vec3::from(b.nor[3]) - Vec3::from(b.nor[4])).length() < 1e-5);
        assert_eq!(Vec3::from(b.nor[0]), Vec3::Y);
    }

    /// A motorbike's rider: every part of the kit has its place in the code,
    /// pipes, limbs and the visor are round in the light, nothing of the
    /// bike says it is a kit.
    #[test]
    fn a_motorbike_s_rider_has_a_kit_and_round_limbs() {
        let sheets = sheet::sheets();
        let id = VehicleModel::Motorbike;
        let model = ocw_assets::shipped::model(id.id());
        let dress = Dress::new(id, &sheets, model.shade_scale(), None);
        let layer = VehicleModel::ALL.iter().position(|m| *m == id).unwrap();
        let mut b = Builder::default();
        let mut names = Vec::new();
        for (i, n) in model.nodes.iter().enumerate() {
            if model.under_named(i, |s| s == "lod1" || s.starts_with("col_")) {
                continue;
            }
            for p in &n.primitives {
                let mat = &model.materials[p.material];
                b.add(p, mat, model.world(i), Vec3::ZERO, &dress);
                names.resize(b.pos.len(), mat.name.clone());
            }
        }
        for (uv, name) in b.uv.iter().zip(&names) {
            let (role, l, part) = decode(uv[0]);
            let kit = KIT.iter().position(|k| k == name);
            assert_eq!(
                kit.is_some(),
                role == Role::Fixed as u32 && l == layer,
                "{name}"
            );
            if let Some(k) = kit {
                assert_eq!(part, k as u32, "{name}");
            }
        }
        for k in KIT {
            assert!(names.iter().any(|n| n == k), "the rider wears no {k}");
        }
        let flat = b.nor.clone();
        b.round();
        for slot in ["jersey", "helmet", "glass", "chrome", "tyre"] {
            let (mut moved, mut all) = (0, 0);
            for ((n, f), name) in b.nor.iter().zip(&flat).zip(&names) {
                if name == slot {
                    all += 1;
                    moved += usize::from(Vec3::from(*n).dot(Vec3::from(*f)) < 0.9999);
                }
            }
            assert!(2 * moved > all, "{slot}: {moved} of {all} normals joined");
        }
    }

    /// The box's edges stay sharp, the car's shoulders are round.
    #[test]
    fn creases_stay_and_round_faces_join() {
        let mut b = Builder::default();
        add_box(
            &mut b,
            Vec3::ZERO,
            Vec3::ONE,
            Role::Paint,
            (sheet::COMMON, blank()),
            [1.0; 4],
        );
        let before = b.nor.clone();
        b.round();
        assert_eq!(before, b.nor);
        // Two faces 30° apart.
        let mut b = Builder::default();
        let (s, c) = 30f32.to_radians().sin_cos();
        let n = Vec3::new(s, c, 0.0);
        let (x, z) = (Vec3::X, Vec3::Z);
        let e = Vec3::new(c, -s, 0.0);
        b.quad(
            [-x, -x + z, z, Vec3::ZERO],
            Vec3::Y,
            Role::Paint,
            [1.0; 4],
            0.5,
        );
        b.quad([Vec3::ZERO, z, z + e, e], n, Role::Paint, [1.0; 4], 0.5);
        b.round();
        let joint = Vec3::from(b.nor[3]);
        assert!((joint - Vec3::from(b.nor[4])).length() < 1e-5);
        assert!(joint.dot(Vec3::Y) < 0.99 && joint.dot(n) < 0.99);
        assert_eq!(Vec3::from(b.nor[0]), Vec3::Y);
    }
}
