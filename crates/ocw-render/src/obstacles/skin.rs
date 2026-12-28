//! What the obstacles are made of (spec 14 Phase 12 K3 *What they are made
//! of*, realism plan TX13): wood with its grain along the rail and up the
//! post, zinc, paint, concrete and the stone of the region's walls, drawn
//! with the material of the houses and bridges (`building.wesl`,
//! `structure.wesl`); hedges with the trees' leaves.

use bevy::prelude::*;
use ocw_assets::props::PlacedPart;
use ocw_sky::season::SeasonDay;
use ocw_world::flora::Species;
use ocw_world::looks::bridge_look::{BEAM, Finish};
use ocw_world::looks::colour::{lin3, mix3};
use ocw_world::looks::house_style::Layer;
use ocw_world::looks::plants::{crown_colour, plant_look};
use ocw_world::looks::wall_look::{WallLook, surface_code};
use ocw_world::trees::hash;

use crate::package::MeshArrays;

/// A surface: its material code (`structure.wesl`), its mean colour
/// (linear) and where on its picture a piece begins.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Skin {
    pub code: u16,
    pub colour: [f32; 3],
    /// Metres along and across.
    pub start: [f32; 2],
}

/// Galvanised steel (guard rails, sign posts).
pub(super) fn zinc() -> Skin {
    plain(Finish::Galvanised, lin3(0.66, 0.68, 0.70))
}

/// A painted plate.
pub(super) fn paint(r: f32, g: f32, b: f32) -> Skin {
    plain(Finish::Painted, lin3(r, g, b))
}

fn plain(finish: Finish, colour: [f32; 3]) -> Skin {
    Skin {
        code: surface_code(finish, 0),
        colour,
        start: [0.0; 2],
    }
}

/// A number (0 – 1) of the place `at`, the `k`-th.
fn own(at: [f32; 2], k: u64) -> f32 {
    // (In centimetres: a tile's and its neighbour's are the same.)
    let c = at.map(|v| (v * 100.0).round() as i64);
    hash(c[0], c[1], k)
}

/// The wood of the fence that begins at `at`: between fresh brown and the
/// silver grey of old wood.
pub(super) fn fence_wood(at: [f32; 2]) -> [f32; 3] {
    let old = 0.4 + 0.55 * own(at, 31);
    mix3(lin3(0.45, 0.33, 0.22), lin3(0.50, 0.46, 0.40), old)
}

/// One piece of wood standing or lying at `at`: a little lighter or darker
/// than its neighbours, cut from another place of the tree.
pub(super) fn timber(wood: [f32; 3], at: [f32; 2], piece: u64) -> Skin {
    let k = 40 + 3 * piece;
    Skin {
        code: surface_code(Finish::Layer(Layer::Timber), BEAM),
        colour: wood.map(|c| c * (0.82 + 0.36 * own(at, k))),
        start: [16.0 * own(at, k + 1), 1.57 * own(at, k + 2)],
    }
}

/// A free wall, `along` m from its beginning.
pub(super) fn wall(look: &WallLook, along: f32) -> Skin {
    Skin {
        code: look.code(),
        colour: look.colour,
        start: [along, 0.0],
    }
}

impl Skin {
    /// Adds a vertex, `uv` metres from the piece's beginning, `edge` m from
    /// its set-off edge.
    pub fn put(&self, m: &mut MeshArrays, p: [f32; 3], n: [f32; 3], uv: [f32; 2], edge: f32) {
        use ocw_world::looks::bridge_look::EDGE;
        let c = self.colour;
        m.positions.push(p);
        m.normals.push(n);
        m.colors.push([c[0], c[1], c[2], 1.0]);
        m.uvs.push([self.start[0] + uv[0], self.start[1] + uv[1]]);
        let edge = if self.code & EDGE == 0 {
            0.0
        } else {
            (edge * 100.0).round().clamp(0.0, 2000.0)
        };
        m.uvs_b.push([f32::from(self.code), edge]);
    }
}

/// What a model's paint slot is made of (`artwork/3dmodels/props/`).
fn finish_of(slot: &str) -> (Finish, u16) {
    match slot {
        "steel" => (Finish::Galvanised, 0),
        "wood" => (Finish::Layer(Layer::Timber), BEAM),
        "concrete" => (Finish::Layer(Layer::Concrete), 0),
        _ => (Finish::Painted, 0),
    }
}

/// Appends a part of a model standing at `foot`: the models have no picture
/// coordinates, they are laid round it here – up along the first and round
/// it along the second for wood, the other way for concrete.
pub(super) fn append(m: &mut MeshArrays, part: &PlacedPart, foot: Vec3) {
    let (finish, flags) = finish_of(&part.slot);
    let wood = finish == Finish::Layer(Layer::Timber);
    let own = if wood {
        timber([1.0; 3], [foot.x, foot.z], 0)
    } else {
        plain(finish, [1.0; 3])
    };
    let base = m.positions.len() as u32;
    for ((p, n), c) in part.positions.iter().zip(&part.normals).zip(&part.colors) {
        let (q, n3) = (Vec3::from(*p) - foot, Vec3::from(*n));
        let round = Vec3::new(-n3.z, 0.0, n3.x).normalize_or_zero();
        let uv = if round == Vec3::ZERO || n3.y.abs() > 0.8 {
            [q.x, q.z]
        } else if wood {
            [q.y, q.dot(round)]
        } else {
            [q.dot(round), q.y]
        };
        let skin = Skin {
            code: surface_code(finish, flags),
            colour: std::array::from_fn(|k| (c[k] * own.colour[k]).clamp(0.0, 1.0)),
            start: own.start,
        };
        skin.put(m, *p, *n, uv, 0.0);
    }
    m.indices.extend(part.indices.iter().map(|i| i + base));
}

/// The leaves of the hedge that begins at `at` (x, height, z) on a day of
/// the season (linear): laurel and other evergreens, or beech, which keeps
/// its dead leaves through the winter. `mild`: where only evergreens grow.
pub(super) fn hedge_leaves(at: [f32; 3], day: Option<&SeasonDay>, mild: bool) -> [f32; 3] {
    let place = [at[0], at[2]];
    let evergreen = mild || own(place, 33) < 0.5;
    let sp = if evergreen {
        Species::Laurel
    } else {
        Species::Beech
    };
    let look = plant_look(day, sp, f64::from(at[1]), own(place, 34) * 2.0 - 1.0);
    let green = crown_colour(sp, &look, own(place, 35), own(place, 36));
    if evergreen {
        return green;
    }
    // (Dry and pale brown, not the autumn's copper any more.)
    let dry = lin3(0.50, 0.39, 0.28).map(|c| c * (0.9 + 0.2 * own(place, 36)));
    mix3(green, dry, 1.0 - look.leaves)
}

/// A vertex of a hedge `up` m over its foot.
pub(super) fn leaf(m: &mut MeshArrays, p: [f32; 3], n: [f32; 3], colour: [f32; 3], up: f32) {
    m.positions.push(p);
    m.normals.push(n);
    m.colors.push([colour[0], colour[1], colour[2], 1.0]);
    m.uvs
        .push([up.max(0.0), crate::crowns::code(crate::crowns::LEAF)]);
}
