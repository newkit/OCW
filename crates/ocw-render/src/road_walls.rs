//! The walls beside the roads in stone and concrete (spec 4.8.3 *What the
//! walls are built of*, realism plan TX13): the retaining walls of the road
//! edges, the tops of the walls between two roads, the walls of the openings
//! under roads and the decks over them.
//!
//! They are laid with the roads ([`crate::road_mesh::side_dress`],
//! [`crate::passages`]) and stay where they are; those only mark the
//! vertices ([`wall`], [`under_deck`], [`deck_face`], [`underside`]). Once a
//! tile's roads are done, [`take`] moves the marked triangles into a mesh of
//! their own, drawn with the material of the houses and bridges
//! (`building.wesl`, `structure.wesl`): the road's material has one
//! coordinate along the road and one across it, a wall needs one along it
//! and one up.
//!
//! - **Courses are level**: a wall's height above the sea is its second
//!   coordinate, so neither a grade nor a joint between two pieces breaks
//!   them.
//! - **Along the wall** the metres run on from piece to piece, whatever laid
//!   them: pieces that meet at a corner of their feet share it.
//! - Nothing is stretched: a metre of wall is a metre of the picture.
//!
//! From afar ([`crate::road_far`]) the walls stay in the road's mesh, in the
//! mean colour of what they are built of ([`paint_far`]).

use std::collections::HashMap;

use bevy::math::{Vec3, Vec3Swizzles};
use ocw_world::looks::bridge_look::EDGE;
use ocw_world::looks::wall_look::{self, WallLook};

use crate::package::MeshArrays;
use crate::road_mesh::{Kind, decode_b};

// The marks (`uv_b.y` of a wall-coded vertex; 0: none, the plain edge of a
// road), each with a distance in centimetres below [`SPAN`].
const SPAN: u32 = 8192;
const WALL: u32 = 1;
const UNDER: u32 = SPAN;
const DECK: u32 = 2 * SPAN;
const BELOW: u32 = 3 * SPAN;

/// A wall stands out of the ground from this height on (m).
pub(crate) const STANDS_M: f32 = 0.15;
/// The road's shader draws its edges this much darker than their colour.
const EDGE_SHADE: f32 = 0.8;
/// Edges are measured up to here (cm, `bridge_look::edge_cm`).
const FAR_CM: f32 = 2000.0;

fn cm(m: f32) -> u32 {
    ((m * 100.0).round().max(0.0) as u32).min(SPAN - 2)
}

/// The mark of a wall's vertex `below` m under its top.
pub(crate) fn wall(below: f32) -> f32 {
    (WALL + cm(below)) as f32
}

/// The mark of a wall that a deck lies on.
pub(crate) fn under_deck() -> f32 {
    UNDER as f32
}

/// The mark of a deck's face `above` m over its lower edge.
pub(crate) fn deck_face(above: f32) -> f32 {
    (DECK + cm(above)) as f32
}

/// The mark of a deck's underside.
pub(crate) fn underside() -> f32 {
    BELOW as f32
}

/// The mark of vertex `i` of a road's mesh (0: none).
fn mark(m: &MeshArrays, i: u32) -> u32 {
    let b = m.uvs_b[i as usize];
    if decode_b(b[0]).1 == Kind::Wall as u8 {
        b[1].round() as u32
    } else {
        0
    }
}

/// One or two triangles that lie in one plane side by side: a wall's quad.
struct Piece {
    tris: Vec<[u32; 3]>,
    middle: Vec3,
    /// Its face's direction (of its first triangle).
    face: Vec3,
}

/// A place on the ground (1 cm).
type Column = [i32; 2];

fn column(p: Vec3) -> Column {
    [p.x, p.z].map(|v| (v * 100.0).round() as i32)
}

fn at(m: &MeshArrays, i: u32) -> Vec3 {
    Vec3::from(m.positions[i as usize])
}

/// Takes the marked triangles out of `roads` and gives them as a mesh for
/// the houses' material; `looks`: what the wall around a place is built of.
pub fn take(roads: &mut MeshArrays, looks: &dyn Fn([f32; 3]) -> WallLook) -> MeshArrays {
    let (pieces, rest) = pieces(roads);
    let mut out = Walls::default();
    if !pieces.is_empty() {
        let along = along_the_walls(roads, &pieces);
        let origin = shift(roads);
        for p in &pieces {
            out.add(roads, p, &along, origin, looks);
        }
        roads.indices = rest;
    }
    unmark(roads);
    out.mesh.shrink_to_fit();
    out.mesh
}

/// The marked triangles in pieces, and the indices of the others.
fn pieces(m: &MeshArrays) -> (Vec<Piece>, Vec<u32>) {
    let marked = |t: &[u32; 3]| t.iter().all(|&i| mark(m, i) > 0);
    let mut rest = Vec::new();
    let mut out: Vec<Piece> = Vec::new();
    // Whether the last piece waits for its second triangle.
    let mut open = false;
    for t in m.indices.as_chunks::<3>().0 {
        if !marked(t) {
            rest.extend(t);
            open = false;
            continue;
        }
        if open
            && let Some(p) = out.last_mut()
            && t.iter().filter(|i| p.tris[0].contains(i)).count() == 2
        {
            p.tris.push(*t);
            open = false;
        } else {
            out.push(Piece {
                tris: vec![*t],
                middle: Vec3::ZERO,
                face: Vec3::ZERO,
            });
            open = true;
        }
    }
    out.retain_mut(|p| {
        let v = || p.tris.iter().flatten().map(|&i| at(m, i));
        p.middle = v().sum::<Vec3>() / v().count() as f32;
        p.face = p
            .tris
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| at(m, i));
                (b - a).cross(c - a)
            })
            .sum::<Vec3>()
            .normalize_or_zero();
        // (Without an area: nothing to draw.)
        p.face != Vec3::ZERO
    });
    (out, rest)
}

/// Whether a piece lies flat: a wall's top, a deck's underside.
fn flat(p: &Piece) -> bool {
    p.face.y.abs() > 0.7
}

/// The two feet of an upright piece and how far apart they are (m).
fn feet(m: &MeshArrays, p: &Piece) -> Option<([Column; 2], f32)> {
    let mut a: Option<Vec3> = None;
    let mut b: Option<Vec3> = None;
    for q in p.tris.iter().flatten().map(|&i| at(m, i)) {
        let c = column(q);
        match (a, b) {
            (None, _) => a = Some(q),
            (Some(x), _) if column(x) == c => {}
            (_, None) => b = Some(q),
            (_, Some(x)) if column(x) == c => {}
            _ => return None,
        }
    }
    let (a, b) = (a?, b?);
    Some(([column(a), column(b)], a.xz().distance(b.xz())))
}

/// The metres along the walls at each of their feet: they run on through
/// all pieces that hang together, from one end to the other.
fn along_the_walls(m: &MeshArrays, pieces: &[Piece]) -> HashMap<Column, f32> {
    let mut next: HashMap<Column, Vec<(Column, f32)>> = HashMap::new();
    // (In the order of the mesh: the same every time.)
    let mut order: Vec<Column> = Vec::new();
    for p in pieces.iter().filter(|p| !flat(p)) {
        let Some(([a, b], d)) = feet(m, p) else {
            continue;
        };
        for (a, b) in [(a, b), (b, a)] {
            let to = next.entry(a).or_insert_with(|| {
                order.push(a);
                Vec::new()
            });
            if !to.iter().any(|t| t.0 == b) {
                to.push((b, d));
            }
        }
    }
    let mut along: HashMap<Column, f32> = HashMap::with_capacity(order.len());
    // From the walls' ends; what is left are rings.
    let ends = order.iter().filter(|c| next[*c].len() == 1);
    for &start in ends.chain(&order) {
        let mut open = vec![(start, 0.0f32)];
        while let Some((c, s)) = open.pop() {
            if along.contains_key(&c) {
                continue;
            }
            along.insert(c, s);
            open.extend(
                next[&c]
                    .iter()
                    .filter(|(n, _)| !along.contains_key(n))
                    .map(|&(n, d)| (n, s + d)),
            );
        }
    }
    along
}

/// Flat pieces are laid by their place in the world, from here (whole
/// repeats of every picture: 2.0, 2.7 and 1.8 m), so that the numbers stay
/// small.
fn shift(m: &MeshArrays) -> [f32; 2] {
    let p = m.positions.first().copied().unwrap_or_default();
    [p[0], p[2]].map(|v| (v / 1080.0).floor() * 1080.0)
}

/// A vertex: its place, normal, place on the picture, codes and colour.
type VertexKey = ([u32; 3], [i16; 3], [u32; 2], [u16; 2], [u32; 2]);

#[derive(Default)]
struct Walls {
    mesh: MeshArrays,
    made: HashMap<VertexKey, u32>,
}

impl Walls {
    fn add(
        &mut self,
        m: &MeshArrays,
        p: &Piece,
        along: &HashMap<Column, f32>,
        origin: [f32; 2],
        looks: &dyn Fn([f32; 3]) -> WallLook,
    ) {
        let kind = mark(m, p.tris[0][0]);
        let look = if kind >= DECK {
            wall_look::deck()
        } else {
            looks(p.middle.to_array())
        };
        let code = look.code();
        let place = place(m, p, along, origin);
        let dry = kind >= BELOW || (UNDER..DECK).contains(&kind);
        // How far from the set-off edge: a wall's top is all of it.
        let edge = |i: u32| match mark(m, i) {
            _ if code & EDGE == 0 => 0.0,
            _ if flat(p) && kind < UNDER && look.coping => 0.0,
            _ if flat(p) || dry => FAR_CM,
            k if k >= DECK => (k - DECK) as f32,
            k => (k - WALL) as f32,
        };
        for t in &p.tris {
            let [a, b, c] = t.map(|i| at(m, i));
            let face = (b - a).cross(c - a);
            if face.length_squared() < 1e-10 {
                continue;
            }
            for &i in t {
                let mut n = Vec3::from(m.normals[i as usize]);
                // (Its top row has the normal of the bank above it.)
                if !flat(p) {
                    n = n.with_y(0.0).try_normalize().unwrap_or(face.normalize());
                }
                // A wall seen from behind is lit from there.
                let n = if n.dot(face) < 0.0 { -n } else { n };
                let v = self.vertex(
                    at(m, i),
                    n,
                    place(at(m, i)),
                    [f32::from(code), edge(i).min(FAR_CM)],
                    [
                        look.colour[0],
                        look.colour[1],
                        look.colour[2],
                        if dry { 0.0 } else { 1.0 },
                    ],
                );
                self.mesh.indices.push(v);
            }
        }
    }

    fn vertex(&mut self, p: Vec3, n: Vec3, uv: [f32; 2], b: [f32; 2], colour: [f32; 4]) -> u32 {
        let key = (
            p.to_array().map(f32::to_bits),
            n.to_array().map(|v| (v * 32767.0).round() as i16),
            uv.map(f32::to_bits),
            b.map(|v| v as u16),
            [colour[1], colour[3]].map(f32::to_bits),
        );
        let m = &mut self.mesh;
        *self.made.entry(key).or_insert_with(|| {
            m.positions.push(p.to_array());
            m.normals.push(n.to_array());
            m.colors.push(colour);
            m.uvs.push(uv);
            m.uvs_b.push(b);
            m.positions.len() as u32 - 1
        })
    }
}

/// Where the points of piece `p` lie on its picture (m along, m up).
fn place<'a>(
    m: &MeshArrays,
    p: &Piece,
    along: &'a HashMap<Column, f32>,
    origin: [f32; 2],
) -> Box<dyn Fn(Vec3) -> [f32; 2] + 'a> {
    if !flat(p) {
        let Some(([a, b], d)) = feet(m, p) else {
            return Box::new(|q| [q.x, q.y]);
        };
        let sa = along.get(&a).copied().unwrap_or(0.0);
        // (Where a ring closes the metres start anew.)
        let sb = match along.get(&b) {
            Some(&s) if ((s - sa).abs() - d).abs() < 0.02 => s,
            _ => sa + d,
        };
        return Box::new(move |q| [if column(q) == a { sa } else { sb }, q.y]);
    }
    // A wall's top goes on from its face: from the outer edge inwards.
    let mut foot: Vec<(Vec3, f32)> = Vec::new();
    for q in p.tris.iter().flatten().map(|&i| at(m, i)) {
        if let Some(&s) = along.get(&column(q))
            && foot.iter().all(|f| column(f.0) != column(q))
        {
            foot.push((q, s));
        }
    }
    if let [(a, sa), (b, sb)] = foot[..]
        && p.face.y > 0.0
    {
        let d = a.xz().distance(b.xz());
        let dir = (b - a).xz() / d.max(1e-3);
        let up = if sb < sa { -1.0 } else { 1.0 };
        return Box::new(move |q| {
            let v = (q - a).xz();
            [sa + up * v.dot(dir), a.y + dir.perp_dot(v).abs()]
        });
    }
    Box::new(move |q| [q.x - origin[0], q.z - origin[1]])
}

/// Takes the marks off what is left in `m` and drops the vertices nothing
/// uses any more.
fn unmark(m: &mut MeshArrays) {
    let n = m.positions.len();
    let marked: Vec<bool> = (0..n as u32).map(|i| mark(m, i) > 0).collect();
    if !marked.contains(&true) {
        return;
    }
    let mut used = vec![false; n];
    for &i in &m.indices {
        used[i as usize] = true;
    }
    let mut to = vec![0u32; n];
    let mut k = 0usize;
    for i in 0..n {
        if marked[i] {
            if !used[i] {
                continue;
            }
            m.uvs_b[i][1] = 0.0;
        }
        to[i] = k as u32;
        m.positions[k] = m.positions[i];
        m.normals[k] = m.normals[i];
        m.colors[k] = m.colors[i];
        m.uvs[k] = m.uvs[i];
        m.uvs_b[k] = m.uvs_b[i];
        k += 1;
    }
    m.positions.truncate(k);
    m.normals.truncate(k);
    m.colors.truncate(k);
    m.uvs.truncate(k);
    m.uvs_b.truncate(k);
    for i in &mut m.indices {
        *i = to[*i as usize];
    }
}

/// The marked vertices of a far road mesh in the mean colour of their wall;
/// the mark left on them (1) tells the road's shader it is one.
pub fn paint_far(far: &mut MeshArrays, looks: &dyn Fn([f32; 3]) -> WallLook) {
    for i in 0..far.positions.len() {
        let k = mark(far, i as u32);
        if k == 0 {
            continue;
        }
        let c = if k >= DECK {
            wall_look::deck()
        } else {
            looks(far.positions[i])
        }
        .colour;
        let c = c.map(|v| (v / EDGE_SHADE).min(1.0));
        far.colors[i] = [c[0], c[1], c[2], far.colors[i][3]];
        far.uvs_b[i][1] = WALL as f32;
    }
}

#[cfg(test)]
mod tests;
