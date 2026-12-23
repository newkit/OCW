//! Measures a bridge's mesh and its texture coordinates (spec 4.8.6
//! *Texture coordinates*): how many metres one unit of u and v covers on
//! every triangle, jumps between neighbouring faces, courses that do not
//! lie level, and the triangles and vertices against a mesh of separate
//! boxes. Used by the unit tests here and by the example `bridge-uv` over
//! the bridges of built worlds; the apps do not use it.

use std::collections::{BTreeMap, HashMap};

use crate::bridges::{
    Arch, BRIDGE_RAILS_TAG, BRIDGES_TAG, Bridge, BridgeMaterial, BridgeMesh, BridgePiece,
    BridgeSource, BridgeStructure, Bridges, DECK_TOP_BELOW_M, FOUNDATION_M, PARAPET_T_M, Pier,
    Railing, TRUSS_INSET_M, apply_bridge_rails, bridge_mesh, deck_bottom, read_bridge_rails,
    read_bridges, suspension_tower_m, truss_height,
};
use crate::graph::EdgeId;
use crate::grid::files::{SECT_PART, read_tile_head, tile_part};
use crate::package::Bytes;

/// One unit of a texture coordinate is one metre within this share.
pub const SCALE_TOLERANCE: f64 = 0.02;
/// Triangles thinner than this are not measured (m): the rounding of
/// their corners is larger than the tolerance.
const THIN_M: f64 = 0.02;
/// Neighbouring faces whose normals differ less than this carry on the
/// same texture (cosine of 30°).
const SMOOTH_COS: f32 = 0.866;

type P = [f64; 3];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn length(a: P) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

/// The metres one unit of u and one unit of v cover on a triangle
/// (infinite where the coordinates do not span it); `None`: too thin to
/// measure.
pub fn metres_per_unit(p: [[f32; 3]; 3], uv: [[f32; 2]; 3]) -> Option<[f64; 2]> {
    let p = p.map(|q| q.map(f64::from));
    let (a, b) = (sub(p[1], p[0]), sub(p[2], p[0]));
    let area2 = length([
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]);
    let longest = length(a).max(length(b)).max(length(sub(p[2], p[1])));
    if longest < THIN_M || area2 / longest < THIN_M {
        return None;
    }
    let d = |k: usize, c: usize| f64::from(uv[k][c]) - f64::from(uv[0][c]);
    let (u1, v1, u2, v2) = (d(1, 0), d(1, 1), d(2, 0), d(2, 1));
    let det = u1 * v2 - u2 * v1;
    if det.abs() < 1e-9 {
        return Some([f64::INFINITY; 2]);
    }
    let mix = |s: f64, t: f64| {
        length([
            (a[0] * s + b[0] * t) / det,
            (a[1] * s + b[1] * t) / det,
            (a[2] * s + b[2] * t) / det,
        ])
    };
    Some([mix(v2, -v1), mix(-u2, u1)])
}

/// The texture scale of one piece of a bridge, walls and level faces
/// apart. Coordinates that run along a curved bridge are exact on its
/// walls; on a face that lies flat (deck, underside, a parapet's top) they
/// are exact on its middle line only – its outer edge is longer, its inner
/// edge shorter by half its width over the curve's radius.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Scale {
    /// Measured area and the part of it beyond [`SCALE_TOLERANCE`] (m²).
    pub area_m2: f64,
    pub beyond_m2: f64,
    /// The largest share a unit is off a metre.
    pub worst: f64,
}

/// What [`measure`] finds on one bridge.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Measured {
    pub triangles: usize,
    pub vertices: usize,
    /// The triangles of the same bridge drawn as separate boxes, each with
    /// all six faces ([`box_triangles`]).
    pub box_triangles: usize,
    /// Per piece; `true`: its faces that lie flat.
    pub scale: BTreeMap<(BridgePiece, bool), Scale>,
    /// Corners two faces of one piece share smoothly but with different
    /// coordinates.
    pub jumps: usize,
    /// Corners of level courses whose v is not the package height.
    pub not_level: usize,
}

/// Measures `b`'s mesh.
pub fn measure(b: &Bridge) -> Measured {
    let m = bridge_mesh(b);
    let mut out = Measured {
        triangles: m.indices.len() / 3,
        vertices: m.positions.len(),
        box_triangles: box_triangles(b),
        ..Default::default()
    };
    for t in m.indices.chunks_exact(3) {
        let t = [t[0], t[1], t[2]].map(|i| i as usize);
        let p = t.map(|i| m.positions[i]);
        let Some(metres) = metres_per_unit(p, t.map(|i| m.uvs[i])) else {
            continue;
        };
        let e = [sub64(p[1], p[0]), sub64(p[2], p[0])];
        let area = length([
            e[0][1] * e[1][2] - e[0][2] * e[1][1],
            e[0][2] * e[1][0] - e[0][0] * e[1][2],
            e[0][0] * e[1][1] - e[0][1] * e[1][0],
        ]) / 2.0;
        let off = metres.iter().map(|m| (m - 1.0).abs()).fold(0.0, f64::max);
        // (An arch's underside starts upright, but spans the bridge's
        // width like the deck.)
        let piece = m.pieces[t[0]];
        let flat = m.normals[t[0]][1].abs() > 0.5 || piece == BridgePiece::ArchUnderside;
        let s = out.scale.entry((piece, flat)).or_default();
        s.area_m2 += area;
        s.worst = s.worst.max(off);
        if off > SCALE_TOLERANCE {
            s.beyond_m2 += area;
        }
    }
    out.jumps = jumps(&m);
    out.not_level = (0..m.positions.len())
        .filter(|&i| {
            let course = match m.pieces[i] {
                BridgePiece::Pier | BridgePiece::Abutment | BridgePiece::ArchWall => true,
                BridgePiece::DeckSide | BridgePiece::DeckEnd => b.level_courses(),
                // (Not its end faces: square to its slope.)
                BridgePiece::Parapet => b.level_courses() && m.normals[i][1].abs() < 1e-3,
                _ => false,
            };
            course && m.normals[i][1].abs() < 0.5 && (m.uvs[i][1] - m.positions[i][1]).abs() > 0.02
        })
        .count();
    out
}

fn sub64(a: [f32; 3], b: [f32; 3]) -> P {
    sub(a.map(f64::from), b.map(f64::from))
}

fn jumps(m: &BridgeMesh) -> usize {
    let mut at: HashMap<(BridgePiece, [u32; 3]), Vec<usize>> = HashMap::new();
    for (i, p) in m.positions.iter().enumerate() {
        at.entry((m.pieces[i], p.map(f32::to_bits)))
            .or_default()
            .push(i);
    }
    let dot = |i: usize, j: usize| -> f32 {
        let (a, b) = (m.normals[i], m.normals[j]);
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    };
    at.values()
        .filter(|same| {
            same.iter().any(|&i| {
                same.iter().any(|&j| {
                    dot(i, j) > SMOOTH_COS
                        && (0..2).any(|c| (m.uvs[i][c] - m.uvs[j][c]).abs() > 0.005)
                })
            })
        })
        .count()
}

/// The triangles of `b` with every member drawn as separate boxes of six
/// faces, one per stretch between two deck points, as before the texture
/// coordinates: the mesh never has more.
pub fn box_triangles(b: &Bridge) -> usize {
    let n = b.points.len();
    if n < 2 {
        return 0;
    }
    let runs = |side: usize| {
        b.rail_runs(side)
            .into_iter()
            .map(|r| r[1] - r[0])
            .filter(|l| *l >= 1e-3)
    };
    let line = |side: usize, inset: f32| -> usize {
        b.rail_lines(side, inset).iter().map(|l| l.len() - 1).sum()
    };
    let len = b.length_m();
    let mut quads = 4 * (n - 1) + 2;
    let mut boxes = 0;
    for side in 0..2 {
        boxes += match b.railing {
            Railing::Parapet => line(side, PARAPET_T_M / 2.0),
            Railing::Rail => {
                2 * line(side, 0.1)
                    + runs(side)
                        .map(|l| (l / 2.0).ceil().max(1.0) as usize + 1)
                        .sum::<usize>()
            }
        };
        match b.structure {
            BridgeStructure::Truss => {
                let h = truss_height(len);
                boxes += runs(side)
                    .map(|l| 4 * (l / h).round().max(1.0) as usize + 1)
                    .sum::<usize>();
            }
            BridgeStructure::Covered => {
                boxes += line(side, TRUSS_INSET_M)
                    + runs(side)
                        .map(|l| (l / 3.0).ceil().max(1.0) as usize + 1)
                        .sum::<usize>();
                quads += 2 * (n - 1);
            }
            BridgeStructure::Suspension => {
                let tower = suspension_tower_m(len);
                let hangers = (0..16)
                    .filter(|&j| {
                        let u = j as f32 / 16.0;
                        (tower * (1.0 - 4.0 * u * (1.0 - u)) + 1.0).min(tower) > 0.5
                    })
                    .count();
                boxes += 2 + 16 + hangers;
            }
            BridgeStructure::Beam | BridgeStructure::Arch => {}
        }
    }
    for (k, s) in [(0, 0.0), (1, len)] {
        let top = b.at(s).0[1] - DECK_TOP_BELOW_M - b.deck_m;
        boxes += usize::from(top - (b.abutment_foot_y[k] - FOUNDATION_M) > 0.1);
    }
    boxes += b
        .piers
        .iter()
        .filter(|p| deck_bottom(b, p.along_m) - (p.foot_y - FOUNDATION_M) > 0.1)
        .count();
    for a in &b.arches {
        let span = (a.to_m - a.from_m).max(0.1);
        let steps = (span.ceil() as usize).clamp(8, 48);
        let gap = |j: usize| {
            let u = j as f32 / steps as f32;
            deck_bottom(b, a.from_m + span * u) > a.underside_y(u) + 0.01
        };
        quads += steps + 2 * (0..steps).filter(|&j| gap(j) || gap(j + 1)).count();
    }
    2 * quads + 12 * boxes
}

/// The bridges of a tile file of a streamed world (`.ocwtile`), their cut
/// railings applied.
pub fn tile_file_bridges(bytes: &[u8]) -> Result<Bridges, String> {
    let head = read_tile_head(bytes)?;
    let mut bridges = Bridges::new();
    let mut rails = Vec::new();
    if let Some(sections) = tile_part(bytes, &head, SECT_PART)? {
        let mut r = Bytes::new(sections);
        for _ in 0..r.u32()? {
            let tag: [u8; 4] = r.arr()?;
            let len = r.u64()? as usize;
            let body = r.take(len)?;
            if &tag == BRIDGES_TAG {
                bridges = read_bridges(body)?;
            } else if &tag == BRIDGE_RAILS_TAG {
                rails = read_bridge_rails(body)?;
            }
        }
    }
    apply_bridge_rails(&mut bridges, rails);
    Ok(bridges)
}

/// The shapes of [`samples`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Level,
    /// 12 % uphill.
    Slope,
    /// Level on a curve of 40 m radius.
    Curve,
    /// The same with 8 % uphill.
    CurveSlope,
    /// Up and down, the slope changing by about 4 % at every point.
    Hump,
    /// Two straights meeting at 60°.
    Corner,
    /// Points every 0.5 m, a dip of 0.6 m in the middle (a deck settled
    /// under a junction's surface).
    Dip,
    /// Its railings cut back in the middle.
    Cut,
}

impl Shape {
    pub const ALL: [Self; 8] = [
        Self::Level,
        Self::Slope,
        Self::Curve,
        Self::CurveSlope,
        Self::Hump,
        Self::Corner,
        Self::Dip,
        Self::Cut,
    ];

    /// Whether it bends in plan.
    pub fn bends(self) -> bool {
        matches!(self, Self::Curve | Self::CurveSlope | Self::Corner)
    }
}

/// Made-up bridges of every structure, railing and material in every
/// [`Shape`]: about 48 m long, 9 m above the ground, a pier or two arches.
pub fn samples() -> Vec<(Shape, Bridge)> {
    let mut out = Vec::new();
    for shape in Shape::ALL {
        let points: Vec<[f32; 3]> = (0..=if shape == Shape::Dip { 96 } else { 12 })
            .map(|i| {
                let s = i as f32 * if shape == Shape::Dip { 0.5 } else { 4.0 };
                let a = s / 40.0;
                match shape {
                    Shape::Level | Shape::Cut => [s, 109.0, 0.0],
                    Shape::Slope => [s, 109.0 + 0.12 * s, 0.0],
                    Shape::Curve => [40.0 * a.sin(), 109.0, 40.0 - 40.0 * a.cos()],
                    Shape::CurveSlope => [40.0 * a.sin(), 109.0 + 0.08 * s, 40.0 - 40.0 * a.cos()],
                    Shape::Hump => [s, 109.0 + s * (48.0 - s) / 192.0, 0.0],
                    Shape::Corner if s <= 24.0 => [s, 109.0, 0.0],
                    Shape::Corner => [24.0 + (s - 24.0) * 0.5, 109.0, (s - 24.0) * 0.866],
                    Shape::Dip => {
                        let t = ((s - 24.0) / 6.0).clamp(-1.0, 1.0);
                        [
                            s,
                            109.0 - 0.3 * (1.0 + (t * std::f32::consts::PI).cos()),
                            0.0,
                        ]
                    }
                }
            })
            .collect();
        for &structure in BridgeStructure::ALL {
            for &material in BridgeMaterial::ALL {
                for &railing in Railing::ALL {
                    let mut b = Bridge {
                        edge: EdgeId(7),
                        osm_way: 42,
                        structure,
                        material,
                        source: BridgeSource::Tagged,
                        railing,
                        width_m: 5.0,
                        deck_m: 0.6,
                        points: points.clone(),
                        abutment_foot_y: [104.0, 104.5],
                        piers: vec![Pier {
                            along_m: 24.0,
                            foot_y: 100.0,
                        }],
                        arches: Vec::new(),
                        rails: None,
                    };
                    let len = b.length_m();
                    if structure == BridgeStructure::Arch {
                        b.arches = [(0.0, len / 2.0), (len / 2.0, len)]
                            .map(|(from_m, to_m)| Arch {
                                from_m,
                                to_m,
                                spring_y: 101.0,
                                crown_y: 107.0,
                            })
                            .to_vec();
                    }
                    if shape == Shape::Cut {
                        b.rails = Some([vec![[0.0, 17.3], [22.1, len]], vec![[3.0, 9.5]]]);
                    }
                    out.push((shape, b));
                }
            }
        }
    }
    out
}

/// A checksum of a mesh rounded to 1/1024 m: the same on every platform.
pub fn digest(m: &BridgeMesh) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    let mut add = |v: i64| {
        for b in v.to_le_bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01B3);
        }
    };
    let round = |v: f32| (f64::from(v) * 1024.0).round() as i64;
    for i in 0..m.positions.len() {
        m.positions[i].iter().for_each(|v| add(round(*v)));
        m.normals[i].iter().for_each(|v| add(round(*v)));
        m.uvs[i].iter().for_each(|v| add(round(*v)));
        add(m.pieces[i] as i64);
    }
    m.indices.iter().for_each(|i| add(i64::from(*i)));
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridges::BridgePart;

    fn label(shape: Shape, b: &Bridge) -> String {
        format!(
            "{shape:?} {:?} {:?} {:?}",
            b.structure, b.material, b.railing
        )
    }

    /// One unit is one metre within 2 % on every wall, member and level
    /// face; on a bending bridge the faces lying flat are off by half their
    /// width over the radius and no more (their middle line is exact).
    #[test]
    fn one_unit_is_one_metre_on_every_part() {
        let mut pieces = std::collections::BTreeSet::new();
        for (shape, b) in samples() {
            let half = b.width_m / 2.0 + crate::bridges::KERB_M + 0.5;
            for ((piece, flat), s) in measure(&b).scale {
                pieces.insert(piece);
                let limit = match (flat, shape) {
                    // (Its steps are shorter than the deck's stretches: a
                    // bend between two of those lies in one step.)
                    (_, Shape::Curve | Shape::CurveSlope)
                        if piece == BridgePiece::ArchUnderside =>
                    {
                        0.35
                    }
                    // Half the width over the radius, and the corner.
                    (true, Shape::Curve | Shape::CurveSlope) => f64::from(half / 40.0) * 1.15,
                    (true, Shape::Corner) => 0.8,
                    _ => SCALE_TOLERANCE,
                };
                assert!(
                    s.worst <= limit,
                    "{}: {piece:?} flat {flat}: {s:?} over {limit}",
                    label(shape, &b)
                );
            }
        }
        // Every piece was measured.
        assert_eq!(pieces.len(), BridgePiece::ALL.len(), "{pieces:?}");
    }

    /// The courses of piers, abutments and arch walls lie level on every
    /// bridge, those of a stone bridge's deck sides and parapets too, on
    /// slopes and curves; no texture jumps along a bridge.
    #[test]
    fn courses_are_level_and_run_on_without_a_jump() {
        for (shape, b) in samples() {
            let m = measure(&b);
            assert_eq!(m.not_level, 0, "{}", label(shape, &b));
            assert_eq!(m.jumps, 0, "{}", label(shape, &b));
        }
    }

    /// A stone bridge's arch walls carry on the deck's side above them: the
    /// same u at the same place along it.
    #[test]
    fn arch_walls_line_up_with_the_deck_side_above() {
        for (shape, b) in samples() {
            if b.structure != BridgeStructure::Arch || !b.level_courses() || shape.bends() {
                continue;
            }
            let m = bridge_mesh(&b);
            let start = |piece: BridgePiece| {
                (0..m.positions.len())
                    .filter(|&i| m.pieces[i] == piece && m.normals[i][2] > 0.9)
                    .map(|i| m.uvs[i][0] - m.positions[i][0])
                    .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), v| {
                        (a.min(v), b.max(v))
                    })
            };
            let (deck, wall, rail) = (
                start(BridgePiece::DeckSide),
                start(BridgePiece::ArchWall),
                start(BridgePiece::Parapet),
            );
            for (lo, hi) in [deck, wall] {
                assert!(
                    (lo - deck.0).abs() < 0.01 && (hi - deck.0).abs() < 0.01,
                    "{shape:?}"
                );
            }
            if b.railing == Railing::Parapet {
                assert!((rail.0 - deck.0).abs() < 0.01 && (rail.1 - deck.0).abs() < 0.01);
            }
        }
    }

    /// Never more triangles than separate boxes, and fewer wherever a
    /// railing runs over a joint; the vertices are shared.
    #[test]
    fn no_more_triangles_than_boxes() {
        for (shape, b) in samples() {
            let m = measure(&b);
            assert!(
                m.triangles < m.box_triangles,
                "{}: {} of {}",
                label(shape, &b),
                m.triangles,
                m.box_triangles
            );
            assert!(m.vertices < 2 * m.box_triangles, "{}", label(shape, &b));
        }
        // By hand: a straight parapet bridge of 12 stretches: 48 + 2 deck
        // quads, two parapets of 48 + 2, three blocks of 6.
        let b = &samples()
            .into_iter()
            .find(|(_, b)| b.structure == BridgeStructure::Beam && b.railing == Railing::Parapet)
            .unwrap()
            .1;
        let m = measure(b);
        assert_eq!(m.triangles, 2 * (50 + 2 * 50 + 3 * 6));
        assert_eq!(m.box_triangles, 2 * (50 + 2 * 12 * 6 + 3 * 6));
    }

    /// No viewer outside sees through a dropped end face: along every ray
    /// at the railings, frames and walls, the first face met is one turned
    /// to the viewer (the back of a face is not drawn).
    #[test]
    fn no_ray_finds_a_hole_where_an_end_face_was() {
        let closed = |p: BridgePiece| {
            !matches!(
                p,
                // Single surfaces: the roof is drawn from both sides, the
                // arch is open where the abutments and piers stand.
                BridgePiece::Roof | BridgePiece::ArchWall | BridgePiece::ArchUnderside
            )
        };
        let mut seed = 7u64;
        let mut random = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 40) as f64 / (1u64 << 24) as f64
        };
        for (shape, b) in samples() {
            if b.material != BridgeMaterial::Wood {
                continue;
            }
            let m = bridge_mesh(&b);
            let tris: Vec<([P; 3], [f32; 3])> = m
                .indices
                .chunks_exact(3)
                .filter(|t| closed(m.pieces[t[0] as usize]))
                .map(|t| {
                    let t = [t[0], t[1], t[2]].map(|i| i as usize);
                    (t.map(|i| m.positions[i].map(f64::from)), m.normals[t[0]])
                })
                .collect();
            for _ in 0..400 {
                // At a point just inside a railing or member …
                let i = (random() * m.positions.len() as f64) as usize % m.positions.len();
                let to = m.positions[i].map(|v| f64::from(v) + (random() - 0.5) * 0.1);
                // … from anywhere around the bridge, above and below (well
                // off it: not from inside a pier).
                let (a, r) = (random() * std::f64::consts::TAU, 70.0 + 60.0 * random());
                let from = [
                    to[0] + r * a.cos(),
                    to[1] + (random() - 0.35) * r,
                    to[2] + r * a.sin(),
                ];
                let d = sub(to, from);
                let d = d.map(|v| v / length(d));
                let first = tris
                    .iter()
                    .filter_map(|(t, _)| hit(from, d, t))
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                if let Some((at, front)) = first {
                    // (Two faces in one place: the drawn one counts.)
                    let drawn = tris
                        .iter()
                        .filter_map(|(t, _)| hit(from, d, t))
                        .any(|(s, f)| f && s < at + 0.012);
                    assert!(
                        front || drawn,
                        "{}: a hole seen from {from:?} at {at} m towards {to:?}",
                        label(shape, &b)
                    );
                }
            }
        }
    }

    /// Where a ray meets a triangle, and whether its front.
    fn hit(o: P, d: P, t: &[P; 3]) -> Option<(f64, bool)> {
        let cross = |a: P, b: P| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let dot = |a: P, b: P| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let (e, f) = (sub(t[1], t[0]), sub(t[2], t[0]));
        let h = cross(d, f);
        let det = dot(e, h);
        if det.abs() < 1e-12 {
            return None;
        }
        let s = sub(o, t[0]);
        let u = dot(s, h) / det;
        let q = cross(s, e);
        let v = dot(d, q) / det;
        let at = dot(f, q) / det;
        (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && at > 0.0).then_some((at, det > 0.0))
    }

    /// The deck's sides shade smoothly along a curve and keep the edge of a
    /// corner.
    #[test]
    fn deck_sides_are_smooth_on_curves_and_sharp_at_corners() {
        for (shape, b) in samples() {
            let m = bridge_mesh(&b);
            let mut normals: HashMap<[u32; 3], Vec<[f32; 3]>> = HashMap::new();
            for i in 0..m.positions.len() {
                if m.pieces[i] == BridgePiece::DeckSide {
                    normals
                        .entry(m.positions[i].map(f32::to_bits))
                        .or_default()
                        .push(m.normals[i]);
                }
            }
            let split = normals.values().filter(|n| n.len() > 1).count();
            // The corner's two sides, top and bottom.
            let want = if shape == Shape::Corner { 4 } else { 0 };
            assert_eq!(split, want, "{}", label(shape, &b));
        }
    }

    /// Every piece names its part and the material the map gives it: thin
    /// rails and cables are never concrete or stone.
    #[test]
    fn pieces_name_their_part_and_material() {
        use BridgeMaterial::{Concrete, Steel, Stone, Wood};
        for (_, b) in samples() {
            let m = bridge_mesh(&b);
            assert_eq!(m.uvs.len(), m.positions.len());
            assert_eq!(m.pieces.len(), m.positions.len());
            for (piece, part) in m.pieces.iter().zip(&m.parts) {
                assert_eq!(piece.part(), *part);
            }
            assert!(m.uvs.iter().flatten().all(|v| v.is_finite()));
        }
        assert_eq!(BridgePiece::Parapet.part(), BridgePart::Railing);
        assert_eq!(BridgePiece::Parapet.material(Concrete), Concrete);
        assert_eq!(BridgePiece::Rail.material(Concrete), Steel);
        assert_eq!(BridgePiece::Rail.material(Wood), Wood);
        assert_eq!(BridgePiece::Post.material(Stone), Steel);
        assert_eq!(BridgePiece::Cable.material(Wood), Steel);
        assert_eq!(BridgePiece::Pier.material(Stone), Stone);
        assert_eq!(BridgePiece::Boards.material(Concrete), Wood);
    }

    /// Two bridges beside each other start their textures at different
    /// places, the same bridge always at the same one.
    #[test]
    fn neighbouring_bridges_start_their_textures_apart() {
        let a = samples().remove(0).1;
        let mut b = a.clone();
        b.osm_way += 1;
        let start = |b: &Bridge| bridge_mesh(b).uvs[0][0];
        assert_eq!(start(&a), start(&a.clone()));
        assert!((start(&a) - start(&b)).abs() > 0.05);
    }
}
