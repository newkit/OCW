//! The roads as drawn from afar (spec 4.5 *Roads by distance*; realism
//! plan O3).
//!
//! Most of a road's triangles are its dress – beside two triangles of
//! carriageway stand fourteen of lips, verges and skirts, and the points
//! along it follow the 5 m grid of the ground – and the fine surfaces of
//! junctions. From a
//! kilometre away a pixel is about a metre wide and nearly all of that is
//! below it. The far mesh is made from the near one, so both show the same
//! road:
//!
//! - **Along the road** a strip keeps the points where any of its lines –
//!   the carriageway's edges, the verges' outer edges, the walls' feet –
//!   leaves a straight line between the kept ones by more than the
//!   tolerances below ([`keep_along`]). The strip's ends are always kept, so
//!   it meets the next strip, the junction surface and the next tile's
//!   roads at the same row.
//! - **Across** it keeps the carriageway, the sidewalk, the verge and the
//!   walls that stand out of the ground ([`FAR_WALL_M`]: the retaining
//!   walls of a mountain road are seen from the other side of the valley).
//!   The 3 cm lip, the kerb's face and the skirts under the ground go.
//! - **Between the strips** (junction surfaces, places, corners, dead ends;
//!   in a town most of the triangles, about a metre each) it keeps the
//!   outline and the heights within the same tolerances
//!   ([`simplify_surface`]), with the corners where the strips meet them.
//!   What cannot be simplified is drawn as it is near.
//!
//! Every vertex is a copy of the near mesh's with its material code, colour
//! and road coordinates, drawn with the same material: the colour does not
//! change where the two meet. The far mesh is only drawn: riders, cars,
//! collisions and the wheels' heights take the road from the strips
//! ([`crate::Pavement`]), never from a mesh.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use bevy::math::{Vec3, Vec3Swizzles};
use ocw_world::junction::rank::Rank;
use ocw_world::surface_lod::{keep_along, off_line, simplify_surface};

use crate::one_surface::Round;
use crate::package::MeshArrays;
use crate::road_mesh::{Kind, NO_STRIP, SKIRT_M, WEAR_FADE_CODE, decode_b};

/// A carriageway edge of the far road lies within this of the near one (m,
/// horizontally: 0.7 pixels of a 1440p picture at 750 m).
pub const FAR_EDGE_M: f32 = 0.3;
/// … and within this of its height (m): less than [`FAR_LIFT_M`], so where
/// the near road lies on the ground the far one does not sink into it.
pub const FAR_HEIGHT_M: f32 = 0.12;
/// The verges' outer edges: horizontally and in height (m).
pub const FAR_VERGE_M: f32 = 0.5;
pub const FAR_VERGE_HEIGHT_M: f32 = 0.25;
/// The walls' feet, under the ground, in height (m); they go this much
/// deeper, so none ends above it.
pub const FAR_FOOT_M: f32 = 0.5;
/// Kept points are at most this far apart (m).
pub const FAR_STEP_M: f32 = 150.0;
/// The far roads lie this much higher than the near ones (m).
pub const FAR_LIFT_M: f32 = 0.12;
/// The crossings and stop lines over the far roads lie this much higher
/// than over the near ones (m): above every far surface.
pub const FAR_OVERLAY_LIFT_M: f32 = FAR_LIFT_M + FAR_HEIGHT_M + 0.02;
/// Walls and drops at a road's edge lower than this above the ground are
/// left out (m).
pub const FAR_WALL_M: f32 = 0.5;

/// Where one side of a strip lies in the near mesh: the first vertex of
/// each row of `n` (`crate::road_mesh::side_dress`).
#[derive(Debug, Clone)]
pub(crate) struct SideRows {
    /// The edge beyond the sidewalk, where the verge starts.
    pub top: u32,
    /// The verge's inner row (at the lip) and outer row.
    pub verge: [u32; 2],
    /// Where the verge is the top of a wall between two roads (spec 4.8.6
    /// *Rule: the wall stands beside the lower road*): its two rows again in
    /// the wall's material (inner, then outer), and at which points.
    pub coping: Option<(u32, Vec<bool>)>,
    /// The wall's upper row (the verge's outer edge) and its foot.
    pub wall: [u32; 2],
    /// The sidewalk: (inner, outer) vertex pairs.
    pub walk: Option<u32>,
}

/// Where a strip lies in the near mesh.
#[derive(Debug, Clone)]
pub(crate) struct StripRows {
    /// Points along the strip.
    pub n: u32,
    /// The carriageway: (left, right) vertex pairs.
    pub surface: u32,
    /// Left and right.
    pub sides: [SideRows; 2],
    /// The indices the rows' triangles take in the near mesh, ascending
    /// (what lies between them – fans, caps – is kept as it is).
    pub spans: [Range<usize>; 3],
}

impl StripRows {
    /// The same where the mesh it lies in comes after `v` vertices and `i`
    /// indices of another.
    pub fn moved(mut self, v: u32, i: usize) -> Self {
        self.surface += v;
        for s in &mut self.sides {
            for at in [&mut s.top]
                .into_iter()
                .chain(&mut s.verge)
                .chain(&mut s.wall)
            {
                *at += v;
            }
            if let Some((at, _)) = &mut s.coping {
                *at += v;
            }
            if let Some(at) = &mut s.walk {
                *at += v;
            }
        }
        self.spans = self.spans.map(|s| s.start + i..s.end + i);
        self
    }
}

/// What the next tiles draw ([`Round`]), as high as the far roads lie.
pub(crate) fn lifted(round: &[Round]) -> Vec<Round> {
    let up = |t: &([Vec3; 3], f32)| (t.0.map(|p| p + Vec3::Y * FAR_LIFT_M), t.1);
    (round.iter())
        .map(|r| Round {
            rank: r.rank,
            tris: r.tris.iter().map(up).collect(),
        })
        .collect()
}

/// Copies vertices of the near mesh into the far one, each once.
struct Copier<'a> {
    near: &'a MeshArrays,
    /// The near triangles' owners and those of what is made now.
    near_own: &'a [u32],
    who: u32,
    out: MeshArrays,
    own: Vec<u32>,
    /// The far vertex of each near one (`u32::MAX`: none yet).
    made: Vec<u32>,
    /// The far copies without wear.
    plain: HashMap<u32, u32>,
}

impl Copier<'_> {
    fn owner(&self, near_tri: usize) -> u32 {
        self.near_own.get(near_tri).copied().unwrap_or(NO_STRIP)
    }

    fn pos(&self, i: u32) -> Vec3 {
        Vec3::from(self.near.positions[i as usize])
    }

    /// The far copy of near vertex `i`, standing at `at` (lifted).
    fn vertex_at(&mut self, i: u32, at: Vec3) -> u32 {
        let k = i as usize;
        if self.made[k] == u32::MAX {
            self.made[k] = self.out.positions.len() as u32;
            let at = at + Vec3::Y * FAR_LIFT_M;
            self.out.positions.push(at.to_array());
            self.out.normals.push(self.near.normals[k]);
            self.out.colors.push(self.near.colors[k]);
            self.out.uvs.push(self.near.uvs[k]);
            self.out.uvs_b.push(self.near.uvs_b[k]);
        }
        self.made[k]
    }

    fn vertex(&mut self, i: u32) -> u32 {
        self.vertex_at(i, self.pos(i))
    }

    /// Near vertex `i` without wear along a road (the ruts, the grass
    /// between them): for triangles that lie across several roads.
    fn plain_vertex(&mut self, i: u32) -> u32 {
        let k = self.vertex(i) as usize;
        let b = self.out.uvs_b[k];
        let plain = [b[0].round() - WEAR_FADE_CODE, b[1]];
        // A dead end's fade is no wear.
        if b == plain || b[0] > b[0].round() {
            return k as u32;
        }
        *self.plain.entry(i).or_insert_with(|| {
            let o = &mut self.out;
            o.positions.push(o.positions[k]);
            o.normals.push(o.normals[k]);
            o.colors.push(o.colors[k]);
            o.uvs.push(o.uvs[k]);
            o.uvs_b.push(plain);
            o.positions.len() as u32 - 1
        })
    }

    /// A triangle of far vertices, unless two of its corners are one point.
    fn tri(&mut self, t: [u32; 3]) {
        let p = t.map(|i| self.out.positions[i as usize]);
        if p[0] != p[1] && p[1] != p[2] && p[2] != p[0] {
            self.out.indices.extend(t);
            self.own.push(self.who);
        }
    }

    /// A quad between far vertices `a0 a1` and `b0 b1` (as
    /// `road_mesh::ribbon` winds it), `flip` the other way round.
    fn quad(&mut self, [a0, a1, b0, b1]: [u32; 4], flip: bool) {
        if flip {
            self.tri([b0, a0, b1]);
            self.tri([a0, a1, b1]);
        } else {
            self.tri([a0, b0, a1]);
            self.tri([b0, b1, a1]);
        }
    }
}

/// How high the wall of a side stands above the ground at point `i` (m).
fn wall_m(m: &MeshArrays, s: &SideRows, i: u32) -> f32 {
    let y = |v: u32| m.positions[(v + i) as usize][1];
    y(s.wall[0]) - y(s.wall[1]) - SKIRT_M
}

/// The points a strip keeps.
fn kept(m: &MeshArrays, s: &StripRows) -> Vec<usize> {
    let p = |v: u32| Vec3::from(m.positions[v as usize]);
    let fade = |v: u32| {
        let x = m.uvs_b[v as usize][0];
        x - x.round()
    };
    let walls: Vec<[bool; 2]> = (0..s.n)
        .map(|i| [0, 1].map(|k| wall_m(m, &s.sides[k], i) > FAR_WALL_M))
        .collect();
    let row = |v: u32, i: usize| v + i as u32;
    let edge = |k: u32, i: usize| s.surface + 2 * i as u32 + k;
    let off = |a: usize, b: usize, i: usize| {
        let mut e = 0.0f32;
        for (k, side) in s.sides.iter().enumerate() {
            let k32 = k as u32;
            let line = |v: [u32; 3], across: f32, height: f32| {
                let [q, a, b] = v.map(|i| m.positions[i as usize]);
                off_line(q, a, b, across, height)
            };
            e = e.max(line(
                [edge(k32, i), edge(k32, a), edge(k32, b)],
                FAR_EDGE_M,
                FAR_HEIGHT_M,
            ));
            let at = |v: u32| [row(v, i), row(v, a), row(v, b)];
            if side.walk.is_some() {
                e = e.max(line(at(side.top), FAR_EDGE_M, FAR_HEIGHT_M));
            }
            e = e.max(line(at(side.verge[1]), FAR_VERGE_M, FAR_VERGE_HEIGHT_M));
            // A foot too high shows a gap under the wall; deeper is fine.
            if walls[i][k] {
                let [q, qa, qb] = at(side.wall[1]).map(p);
                let l = (qb - qa).xz().length().max(1e-3);
                let t = ((q - qa).xz().length() / l).clamp(0.0, 1.0);
                e = e.max((qa.y + (qb.y - qa.y) * t - q.y) / FAR_FOOT_M);
            }
        }
        // The dead ends' fade runs over its own metres.
        let (fa, fb) = (fade(edge(0, a)), fade(edge(0, b)));
        let t = (i - a) as f32 / (b - a) as f32;
        e.max((fade(edge(0, i)) - (fa + (fb - fa) * t)).abs() / 0.05)
    };
    let must_split = |a: usize, b: usize| {
        let (l0, r0) = (p(edge(0, a)).xz(), p(edge(1, a)).xz());
        let (l1, r1) = (p(edge(0, b)).xz(), p(edge(1, b)).xz());
        // Too long, or turned over (`road_mesh::quad_flipped`).
        l0.midpoint(r0).distance(l1.midpoint(r1)) > FAR_STEP_M
            || (r0 - l0).perp_dot(l1 - l0) > 1e-6
            || (r1 - r0).perp_dot(l1 - r0) > 1e-6
    };
    keep_along(s.n as usize, off, must_split)
}

/// The far mesh of the road mesh `near` with its `strips` (before its
/// surfaces are cut at each other and the seams are stitched: their rows are
/// where they were laid), and each triangle's owner by those of the near ones
/// (`own`, indices into `ranks`; empty: nobody's).
pub(crate) fn far_mesh(
    near: &MeshArrays,
    strips: &[StripRows],
    own: &[u32],
    ranks: &[Rank],
) -> (MeshArrays, Vec<u32>) {
    let mut c = Copier {
        near,
        near_own: own,
        who: NO_STRIP,
        out: MeshArrays::default(),
        own: Vec::new(),
        made: vec![u32::MAX; near.positions.len()],
        plain: HashMap::new(),
    };
    let mut between: Vec<usize> = Vec::new();
    let mut next = 0;
    for s in strips {
        for span in &s.spans {
            seen_from_afar(near, next..span.start, &mut between);
            next = span.end;
        }
        c.who = c.owner(s.spans[0].start / 3);
        strip(&mut c, s);
    }
    seen_from_afar(near, next..near.indices.len(), &mut between);
    surfaces(&mut c, strips, &between, ranks);
    (c.out, c.own)
}

/// The near triangles (by number) of `span` that are seen from afar: every
/// surface, and walls that stand out of the ground.
fn seen_from_afar(near: &MeshArrays, span: Range<usize>, out: &mut Vec<usize>) {
    let first = span.start / 3;
    for (k, t) in near.indices[span].as_chunks::<3>().0.iter().enumerate() {
        let kind = decode_b(near.uvs_b[t[0] as usize][0]).1;
        if kind == Kind::Kerb as u8 {
            continue;
        }
        if kind == Kind::Wall as u8 {
            let y = t.map(|i| near.positions[i as usize][1]);
            let high = y[0].max(y[1]).max(y[2]) - y[0].min(y[1]).min(y[2]);
            if high <= FAR_WALL_M + SKIRT_M {
                continue;
            }
        }
        out.push(first + k);
    }
}

/// A place in the near mesh: vertices closer than a centimetre are one.
fn cell(p: [f32; 3]) -> [i32; 3] {
    p.map(|x| (x * 100.0).round() as i32)
}

/// Adds the near triangles `tris` between the strips, simplified piece by
/// piece: what hangs together and has one material code. A piece is its
/// biggest road's.
fn surfaces(c: &mut Copier<'_>, strips: &[StripRows], between: &[usize], ranks: &[Rank]) {
    let near = c.near;
    let of_near = |&k: &usize| -> [u32; 3] { std::array::from_fn(|i| near.indices[3 * k + i]) };
    let tris: Vec<[u32; 3]> = between.iter().map(of_near).collect();
    // Welded: one point per place, one group per material.
    let mut points: Vec<[f32; 3]> = Vec::new();
    let mut point_of: HashMap<[i32; 3], u32> = HashMap::new();
    let code = |i: u32| {
        let b = near.uvs_b[i as usize];
        // (A wall's second number is a place on it, `road_walls`.)
        let wall = decode_b(b[0]).1 == Kind::Wall as u8;
        (b[0].round() as u32, if wall { 0 } else { b[1].to_bits() })
    };
    let mut welded: Vec<[u32; 3]> = Vec::with_capacity(tris.len());
    for t in &tris {
        welded.push(t.map(|i| {
            let p = near.positions[i as usize];
            *point_of.entry(cell(p)).or_insert_with(|| {
                points.push(p);
                points.len() as u32 - 1
            })
        }));
    }
    // Which piece each triangle is of: across shared edges of one code.
    let mut parent: Vec<u32> = (0..tris.len() as u32).collect();
    fn root(parent: &mut [u32], mut i: u32) -> u32 {
        while parent[i as usize] != i {
            parent[i as usize] = parent[parent[i as usize] as usize];
            i = parent[i as usize];
        }
        i
    }
    // The edges with their triangles, sorted: one list instead of a map of
    // lists, which took more memory than the whole road mesh.
    let mut beside: Vec<([u32; 2], u32)> = Vec::with_capacity(3 * tris.len());
    for (k, t) in welded.iter().enumerate() {
        for e in 0..3 {
            let (a, b) = (t[e], t[(e + 1) % 3]);
            beside.push(([a.min(b), a.max(b)], k as u32));
        }
    }
    beside.sort_unstable();
    let codes: Vec<(u32, u32)> = tris.iter().map(|t| code(t[0])).collect();
    for of in beside.chunk_by(|a, b| a.0 == b.0) {
        for (i, &(_, k)) in of.iter().enumerate() {
            for &(_, o) in &of[..i] {
                if codes[o as usize] == codes[k as usize] {
                    let (x, y) = (root(&mut parent, k), root(&mut parent, o));
                    parent[x.max(y) as usize] = x.min(y);
                }
            }
        }
    }
    drop(codes);
    let mut pieces: std::collections::BTreeMap<u32, Vec<u32>> = Default::default();
    for k in 0..tris.len() as u32 {
        pieces.entry(root(&mut parent, k)).or_default().push(k);
    }
    // The corners that stay: the strips' end rows, and where the piece on
    // the outline's other side changes (both sides then keep the same line).
    let mut pins: HashSet<u32> = HashSet::new();
    for s in strips {
        for i in [0, s.n - 1] {
            let rows = [s.surface + 2 * i, s.surface + 2 * i + 1]
                .into_iter()
                .chain(
                    s.sides
                        .iter()
                        .flat_map(|d| [d.top + i, d.verge[0] + i, d.verge[1] + i]),
                );
            for v in rows {
                if let Some(p) = point_of.get(&cell(near.positions[v as usize])) {
                    pins.insert(*p);
                }
            }
        }
    }
    drop(point_of);
    let mut sides: HashMap<u32, Vec<u32>> = HashMap::new();
    for of in beside.chunk_by(|a, b| a.0 == b.0) {
        let mut s: Vec<u32> = of.iter().map(|&(_, k)| root(&mut parent, k)).collect();
        s.sort_unstable();
        s.dedup();
        if of.len() == 1 || s.len() > 1 {
            for p in of[0].0 {
                match sides.entry(p) {
                    Entry::Vacant(e) => {
                        e.insert(s.clone());
                    }
                    Entry::Occupied(e) if *e.get() != s => {
                        pins.insert(p);
                    }
                    Entry::Occupied(_) => {}
                }
            }
        }
    }
    drop((beside, parent, sides));
    let rank = |o: u32| ranks.get(o as usize).copied().unwrap_or(Rank::LAST);
    for of in pieces.values() {
        let owners = of.iter().map(|&k| c.owner(between[k as usize]));
        c.who = owners.min_by_key(|&o| (rank(o), o)).unwrap_or(NO_STRIP);
        let kind = decode_b(near.uvs_b[tris[of[0] as usize][0] as usize][0]).1;
        let few = [1.0, 0.25]
            .into_iter()
            .take(if of.len() > 2 && kind != Kind::Wall as u8 {
                2
            } else {
                0
            })
            .find_map(|f| {
                let t: Vec<[u32; 3]> = of.iter().map(|&k| welded[k as usize]).collect();
                let (e, h) = if kind == Kind::Shoulder as u8 {
                    (FAR_VERGE_M, FAR_VERGE_HEIGHT_M)
                } else {
                    (FAR_EDGE_M, FAR_HEIGHT_M)
                };
                simplify_surface(&points, &t, &|p| pins.contains(&p), f * e, f * h)
            })
            .filter(|t| t.len() < of.len());
        let Some(few) = few else {
            for &k in of {
                let t = tris[k as usize].map(|i| c.vertex(i));
                c.tri(t);
            }
            continue;
        };
        let mut copy: HashMap<u32, u32> = HashMap::new();
        for &k in of {
            for (p, v) in welded[k as usize].into_iter().zip(tris[k as usize]) {
                copy.entry(p).or_insert(v);
            }
        }
        for t in few {
            let t = t.map(|p| copy[&p]);
            let run = road_coordinates_run(near, t);
            let t = t.map(|i| if run { c.vertex(i) } else { c.plain_vertex(i) });
            c.tri(t);
        }
    }
}

/// Whether the road coordinates run evenly over the triangle: its corners
/// are as far apart in them as they are on the ground. (A junction's
/// vertices take them from the nearest of its roads.)
fn road_coordinates_run(m: &MeshArrays, t: [u32; 3]) -> bool {
    (0..3).all(|k| {
        let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
        let (p, q) = (Vec3::from(m.positions[a]), Vec3::from(m.positions[b]));
        let (u, v) = (m.uvs[a], m.uvs[b]);
        ((u[0] - v[0]).hypot(u[1] - v[1]) - p.xz().distance(q.xz())).abs() < 1.0
    })
}

fn strip(c: &mut Copier<'_>, s: &StripRows) {
    let near = c.near;
    let kept = kept(near, s);
    for w in kept.windows(2) {
        let (a, b) = (w[0] as u32, w[1] as u32);
        let v = [
            s.surface + 2 * a,
            s.surface + 2 * b,
            s.surface + 2 * a + 1,
            s.surface + 2 * b + 1,
        ]
        .map(|i| c.vertex(i));
        c.quad(v, false);
        for (k, side) in s.sides.iter().enumerate() {
            let flip = k == 0;
            if let Some(walk) = side.walk {
                let v = [
                    walk + 2 * a,
                    walk + 2 * b,
                    walk + 2 * a + 1,
                    walk + 2 * b + 1,
                ]
                .map(|i| c.vertex(i));
                c.quad(v, flip);
            }
            let [inner, outer] = match &side.coping {
                Some((top, at)) if at[a as usize] && at[b as usize] => [*top, top + s.n],
                _ => side.verge,
            };
            let width = |i: u32| (c.pos(outer + i) - c.pos(side.top + i)).xz().length();
            // None on a bridge deck.
            if width(a).max(width(b)) > 1e-3 {
                // From the surface's edge: no lip between them.
                let v = [
                    c.vertex_at(inner + a, c.pos(side.top + a)),
                    c.vertex_at(inner + b, c.pos(side.top + b)),
                    c.vertex(outer + a),
                    c.vertex(outer + b),
                ];
                c.quad(v, flip);
            }
            if (a..=b).any(|i| wall_m(near, side, i) > FAR_WALL_M) {
                let [top, foot] = side.wall;
                let deep = Vec3::Y * FAR_FOOT_M;
                let v = [
                    c.vertex(top + a),
                    c.vertex(top + b),
                    c.vertex_at(foot + a, c.pos(foot + a) - deep),
                    c.vertex_at(foot + b, c.pos(foot + b) - deep),
                ];
                // Both faces: seen from below a hairpin's upper leg too.
                c.quad(v, flip);
                c.quad(v, !flip);
            }
        }
    }
}

#[cfg(test)]
mod tests;
