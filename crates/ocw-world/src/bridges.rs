//! Bridges (spec §4.8.6): the structures the world builder plans for bridge
//! stretches of the road graph – OSM `bridge=*` ways, roads inside
//! `man_made=bridge` outlines and detected crossings of water or deep gaps
//! – and their geometry (deck, parapets or railings, piers, abutments,
//! arches, truss sides, a roof on covered bridges). Pure data and
//! geometry; the client colours the parts by material (`ocw-render`).
//!
//! Section `BRDG` (optional, readers that do not know it skip it):
//!
//! ```text
//! layout version: u32 (1)
//! tile count: u32, then per tile:
//!   tile x, z: i32 i32   bridge count: u32, then per bridge:
//!     edge id: u64   osm way: i64
//!     structure, material, source, railing: u8 × 4
//!     width, deck thickness: f32 f32
//!     point count: u32, points (deck top centreline): [f32; 3]
//!     abutment foot at start and end: f32 f32
//!     pier count: u32, per pier: along (m), foot y: f32 f32
//!     arch count: u32, per arch: from, to (m), spring y, crown y: f32 × 4
//! ```
//!
//! Section `BRRL` (optional, decision 2026-12-20; only the bridges whose
//! railings the builder cut back at a junction, [`crate::bridge_clip`];
//! readers that do not know it draw both railings full length):
//!
//! ```text
//! layout version: u32 (1)
//! record count: u32, then per record:
//!   tile x, z: i32 i32   bridge index in the tile's BRDG list: u32
//!   per side (left, right): run count u32, runs (from, to m): [f32; 2]
//! ```

use std::collections::BTreeMap;

use crate::graph::EdgeId;
use crate::package::{Bytes, TileKey, WorldPackage};

pub const BRIDGES_TAG: &[u8; 4] = b"BRDG";
const BRIDGES_VERSION: u32 = 1;
pub const BRIDGE_RAILS_TAG: &[u8; 4] = b"BRRL";
const BRIDGE_RAILS_VERSION: u32 = 1;

/// How a bridge carries its deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BridgeStructure {
    /// Beam or slab on piers (most concrete and steel road bridges).
    Beam,
    /// Masonry or concrete arches under the deck.
    Arch,
    /// A steel or wooden truss on both sides.
    Truss,
    /// A suspension or cable-stayed bridge: towers and cables.
    Suspension,
    /// A covered (roofed) wooden bridge.
    Covered,
}

/// What a bridge is built of (OSM `bridge:material`, else by structure and
/// road class).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BridgeMaterial {
    Concrete,
    Stone,
    Steel,
    Wood,
}

/// Why the builder made a bridge here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BridgeSource {
    /// OSM `bridge=*` on the way.
    Tagged,
    /// Inside a `man_made=bridge` outline.
    Outline,
    /// Detected: an untagged road over water.
    Water,
    /// Detected: an untagged road high over a gap or valley.
    Gap,
}

/// The edges of the deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Railing {
    /// Solid parapet walls (stone, concrete).
    Parapet,
    /// Posts and rails (steel, wood; paths and cycle bridges).
    Rail,
}

macro_rules! codes {
    ($t:ty, [$($v:ident),*]) => {
        impl $t {
            pub const ALL: &'static [$t] = &[$(<$t>::$v),*];
            pub fn code(self) -> u8 {
                Self::ALL.iter().position(|v| *v == self).expect("listed") as u8
            }
            pub fn from_code(c: u8) -> Option<Self> {
                Self::ALL.get(usize::from(c)).copied()
            }
        }
    };
}
codes!(BridgeStructure, [Beam, Arch, Truss, Suspension, Covered]);
codes!(BridgeMaterial, [Concrete, Stone, Steel, Wood]);
codes!(BridgeSource, [Tagged, Outline, Water, Gap]);
codes!(Railing, [Parapet, Rail]);

/// A pier under the deck.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pier {
    /// Metres along the deck from its start.
    pub along_m: f32,
    /// Height of its foot (the ground or river bed).
    pub foot_y: f32,
}

/// One arch under the deck, between two supports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arch {
    pub from_m: f32,
    pub to_m: f32,
    /// Height of the arch at its ends (springing) and its top (crown).
    pub spring_y: f32,
    pub crown_y: f32,
}

impl Arch {
    /// The underside's height at `u` (0: `from_m`, 1: `to_m`): a half
    /// ellipse from the springing to the crown, as drawn.
    pub fn underside_y(&self, u: f32) -> f32 {
        self.spring_y
            + (self.crown_y - self.spring_y) * (1.0 - (2.0 * u - 1.0).powi(2)).max(0.0).sqrt()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bridge {
    /// The (first) road edge the bridge carries.
    pub edge: EdgeId,
    pub osm_way: i64,
    pub structure: BridgeStructure,
    pub material: BridgeMaterial,
    pub source: BridgeSource,
    pub railing: Railing,
    /// Width of the carriageway on it (the deck is wider by its kerbs).
    pub width_m: f32,
    /// Deck thickness under the road surface.
    pub deck_m: f32,
    /// Deck top centreline (the road surface), package metres.
    pub points: Vec<[f32; 3]>,
    /// Foot heights of the abutments at the start and the end.
    pub abutment_foot_y: [f32; 2],
    pub piers: Vec<Pier>,
    pub arches: Vec<Arch>,
    /// Where the railings stand, per side (left, right of the deck's
    /// direction): runs `[from, to]` in metres along the deck (section
    /// `BRRL`; `None`: both full length). The builder cuts them back where
    /// they would enter another road's carriageway or a junction surface
    /// (decision 2026-12-20: no wall, railing or pillar on a road surface;
    /// [`crate::bridge_clip`]).
    pub rails: Option<RailRuns>,
}

impl Bridge {
    /// The railing runs of `side` (0: left, 1: right of the deck's
    /// direction) in metres along the deck.
    pub fn rail_runs(&self, side: usize) -> Vec<[f32; 2]> {
        match &self.rails {
            Some(r) => r[side.min(1)].clone(),
            None => vec![[0.0, self.length_m()]],
        }
    }

    /// The point `off` metres right (negative: left) of the deck's centre
    /// line at `along` metres, at the deck top's height: between the
    /// points' cross-section frames ([`frame`]), as the railings are drawn.
    pub fn side_point(&self, along: f32, off: f32) -> [f32; 3] {
        let n = self.points.len();
        let at = |i: usize| {
            let (c, r) = frame(&self.points, i);
            add(c, scale(r, off))
        };
        if n < 2 {
            return self.points.first().copied().unwrap_or_default();
        }
        let mut walked = 0.0;
        for i in 0..n - 1 {
            let (a, b) = (self.points[i], self.points[i + 1]);
            let len = (b[0] - a[0]).hypot(b[2] - a[2]);
            if walked + len >= along || i == n - 2 {
                let t = if len > 1e-6 {
                    ((along - walked) / len).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let (p, q) = (at(i), at(i + 1));
                return add(p, scale(sub(q, p), t));
            }
            walked += len;
        }
        at(n - 1)
    }

    /// The railing's centre line of `side` (0: left, 1: right) `inset`
    /// metres inside the deck's edge, one polyline per run (the deck's
    /// points within it and its ends), at the deck top's height.
    pub fn rail_lines(&self, side: usize, inset: f32) -> Vec<Vec<[f32; 3]>> {
        let n = self.points.len();
        if n < 2 {
            return Vec::new();
        }
        let sign = if side == 0 { -1.0 } else { 1.0 };
        let off = sign * (self.width_m / 2.0 + KERB_M - inset);
        let mut along = vec![0.0f32; n];
        for i in 1..n {
            let (p, q) = (self.points[i - 1], self.points[i]);
            along[i] = along[i - 1] + (q[0] - p[0]).hypot(q[2] - p[2]);
        }
        let mut out = Vec::new();
        for [from, to] in self.rail_runs(side) {
            if to - from < 1e-3 {
                continue;
            }
            let mut line = vec![self.side_point(from, off)];
            for (i, &a) in along.iter().enumerate() {
                if a > from + 1e-3 && a < to - 1e-3 {
                    let (c, r) = frame(&self.points, i);
                    line.push(add(c, scale(r, off)));
                }
            }
            line.push(self.side_point(to, off));
            out.push(line);
        }
        out
    }

    /// Whether the courses of its deck sides and parapets lie level (cut
    /// stone, as in the arch walls and piers under them) instead of
    /// following the deck's slope (formwork, beams and boards).
    pub fn level_courses(&self) -> bool {
        self.material == BridgeMaterial::Stone
    }

    /// Length along the deck (horizontal).
    pub fn length_m(&self) -> f32 {
        self.points
            .windows(2)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][2] - w[0][2]))
            .sum()
    }

    /// Deck top centre at `along` metres (clamped), and the horizontal
    /// direction there.
    pub fn at(&self, along: f32) -> ([f32; 3], [f32; 2]) {
        let mut walked = 0.0;
        for w in self.points.windows(2) {
            let (a, b) = (w[0], w[1]);
            let len = (b[0] - a[0]).hypot(b[2] - a[2]);
            if len < 1e-6 {
                continue;
            }
            if walked + len >= along {
                let t = ((along - walked) / len).clamp(0.0, 1.0);
                let p = [
                    a[0] + (b[0] - a[0]) * t,
                    a[1] + (b[1] - a[1]) * t,
                    a[2] + (b[2] - a[2]) * t,
                ];
                return (p, [(b[0] - a[0]) / len, (b[2] - a[2]) / len]);
            }
            walked += len;
        }
        let n = self.points.len();
        let (a, b) = (self.points[n.saturating_sub(2)], self.points[n - 1]);
        let len = (b[0] - a[0]).hypot(b[2] - a[2]).max(1e-6);
        (b, [(b[0] - a[0]) / len, (b[2] - a[2]) / len])
    }

    /// Distance of `(x, z)` from the deck centreline in the horizontal and
    /// the deck height at its foot point.
    pub fn deck_near(&self, x: f32, z: f32) -> Option<(f32, f32)> {
        let mut best: Option<(f32, f32)> = None;
        for w in self.points.windows(2) {
            let (a, b) = (w[0], w[1]);
            let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
            let l2 = dx * dx + dz * dz;
            let t = if l2 > 0.0 {
                (((x - a[0]) * dx + (z - a[2]) * dz) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let d = (x - a[0] - dx * t).hypot(z - a[2] - dz * t);
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, a[1] + (b[1] - a[1]) * t));
            }
        }
        best
    }
}

/// Bridges by tile (the tile of the deck's middle point).
pub type Bridges = BTreeMap<TileKey, Vec<Bridge>>;

/// The bridges whose decks may reach into tile `key`: those of its tile and
/// the eight around it (a bridge belongs to the tile of its middle).
pub fn bridges_near(pkg: &WorldPackage, key: TileKey) -> Vec<&Bridge> {
    let Some(t) = &pkg.bridges else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for dz in -1..=1 {
        for dx in -1..=1 {
            if let Some(v) = t.get(&TileKey {
                x: key.x + dx,
                z: key.z + dz,
            }) {
                out.extend(v.iter());
            }
        }
    }
    out
}

pub fn write_bridges(t: &Bridges, b: &mut Vec<u8>) {
    b.extend(BRIDGES_VERSION.to_le_bytes());
    b.extend((t.len() as u32).to_le_bytes());
    for (key, list) in t {
        b.extend(key.x.to_le_bytes());
        b.extend(key.z.to_le_bytes());
        b.extend((list.len() as u32).to_le_bytes());
        for br in list {
            b.extend(br.edge.0.to_le_bytes());
            b.extend(br.osm_way.to_le_bytes());
            b.extend([
                br.structure.code(),
                br.material.code(),
                br.source.code(),
                br.railing.code(),
            ]);
            b.extend(br.width_m.to_le_bytes());
            b.extend(br.deck_m.to_le_bytes());
            b.extend((br.points.len() as u32).to_le_bytes());
            for p in &br.points {
                for c in p {
                    b.extend(c.to_le_bytes());
                }
            }
            for y in br.abutment_foot_y {
                b.extend(y.to_le_bytes());
            }
            b.extend((br.piers.len() as u32).to_le_bytes());
            for p in &br.piers {
                b.extend(p.along_m.to_le_bytes());
                b.extend(p.foot_y.to_le_bytes());
            }
            b.extend((br.arches.len() as u32).to_le_bytes());
            for a in &br.arches {
                for v in [a.from_m, a.to_m, a.spring_y, a.crown_y] {
                    b.extend(v.to_le_bytes());
                }
            }
        }
    }
}

pub fn read_bridges(bytes: &[u8]) -> Result<Bridges, String> {
    let mut r = Bytes::new(bytes);
    let version = r.u32()?;
    if version != BRIDGES_VERSION {
        return Err(format!("bridges layout {version} is not supported"));
    }
    let mut out = Bridges::new();
    for _ in 0..r.u32()? {
        let key = TileKey {
            x: r.i32()?,
            z: r.i32()?,
        };
        let n = r.u32()?;
        let mut list = Vec::with_capacity(n.min(1 << 12) as usize);
        for _ in 0..n {
            let edge = EdgeId(r.u64()?);
            let osm_way = r.i64()?;
            let codes: [u8; 4] = r.arr()?;
            let bad = |what: &str, c: u8| format!("unknown bridge {what} {c}");
            let structure =
                BridgeStructure::from_code(codes[0]).ok_or_else(|| bad("structure", codes[0]))?;
            let material =
                BridgeMaterial::from_code(codes[1]).ok_or_else(|| bad("material", codes[1]))?;
            let source =
                BridgeSource::from_code(codes[2]).ok_or_else(|| bad("source", codes[2]))?;
            let railing = Railing::from_code(codes[3]).ok_or_else(|| bad("railing", codes[3]))?;
            let (width_m, deck_m) = (r.f32()?, r.f32()?);
            let np = r.u32()?;
            let points = (0..np)
                .map(|_| Ok([r.f32()?, r.f32()?, r.f32()?]))
                .collect::<Result<Vec<_>, String>>()?;
            if points.len() < 2 {
                return Err("bridge with fewer than two points".into());
            }
            let abutment_foot_y = [r.f32()?, r.f32()?];
            let piers = (0..r.u32()?)
                .map(|_| {
                    Ok(Pier {
                        along_m: r.f32()?,
                        foot_y: r.f32()?,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            let arches = (0..r.u32()?)
                .map(|_| {
                    Ok(Arch {
                        from_m: r.f32()?,
                        to_m: r.f32()?,
                        spring_y: r.f32()?,
                        crown_y: r.f32()?,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            list.push(Bridge {
                edge,
                osm_way,
                structure,
                material,
                source,
                railing,
                width_m,
                deck_m,
                points,
                abutment_foot_y,
                piers,
                arches,
                rails: None,
            });
        }
        out.insert(key, list);
    }
    r.finish("bridges section")?;
    Ok(out)
}

/// The cut railings of section `BRRL`: tile, index in the tile's list and
/// the runs per side.
pub type BridgeRailRecords = Vec<(TileKey, u32, RailRuns)>;

/// A bridge's railing runs per side (left, right), metres along the deck.
pub type RailRuns = [Vec<[f32; 2]>; 2];

/// Writes section `BRRL` for the bridges with cut railings; `false` (and
/// nothing written) when every railing runs full length.
pub fn write_bridge_rails(t: &Bridges, b: &mut Vec<u8>) -> bool {
    let records: Vec<(TileKey, u32, &RailRuns)> = t
        .iter()
        .flat_map(|(key, list)| {
            list.iter()
                .enumerate()
                .filter_map(move |(i, br)| br.rails.as_ref().map(|r| (*key, i as u32, r)))
        })
        .collect();
    if records.is_empty() {
        return false;
    }
    b.extend(BRIDGE_RAILS_VERSION.to_le_bytes());
    b.extend((records.len() as u32).to_le_bytes());
    for (key, i, rails) in records {
        b.extend(key.x.to_le_bytes());
        b.extend(key.z.to_le_bytes());
        b.extend(i.to_le_bytes());
        for runs in rails {
            b.extend((runs.len() as u32).to_le_bytes());
            for r in runs {
                b.extend(r[0].to_le_bytes());
                b.extend(r[1].to_le_bytes());
            }
        }
    }
    true
}

pub fn read_bridge_rails(bytes: &[u8]) -> Result<BridgeRailRecords, String> {
    let mut r = Bytes::new(bytes);
    let version = r.u32()?;
    if version != BRIDGE_RAILS_VERSION {
        return Err(format!("bridge railings layout {version} is not supported"));
    }
    let n = r.u32()?;
    let mut out = Vec::with_capacity(n.min(1 << 16) as usize);
    for _ in 0..n {
        let key = TileKey {
            x: r.i32()?,
            z: r.i32()?,
        };
        let i = r.u32()?;
        let mut side = || -> Result<Vec<[f32; 2]>, String> {
            (0..r.u32()?)
                .map(|_| Ok([r.f32()?, r.f32()?]))
                .collect::<Result<Vec<_>, String>>()
        };
        let left = side()?;
        let right = side()?;
        out.push((key, i, [left, right]));
    }
    r.finish("bridge railings section")?;
    Ok(out)
}

/// Puts the runs of section `BRRL` on their bridges (records of tiles or
/// bridges that are not there are left out).
pub fn apply_bridge_rails(t: &mut Bridges, records: BridgeRailRecords) {
    for (key, i, rails) in records {
        if let Some(b) = t.get_mut(&key).and_then(|l| l.get_mut(i as usize)) {
            b.rails = Some(rails);
        }
    }
}

// --- Geometry ---------------------------------------------------------------

/// The parts of a bridge, for colours (`ocw-render`); what a face is in
/// detail: [`BridgePiece`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BridgePart {
    /// Deck top beside the road, kerbs, sides and underside.
    Deck,
    /// Parapet walls, rails and posts.
    Railing,
    Pier,
    Abutment,
    /// Arch spandrels and the arch underside.
    Arch,
    /// Truss members, towers and cables.
    Frame,
    Roof,
}

/// What a face of a bridge is, for its texture (spec 4.8.6 *Texture
/// coordinates*). Every vertex of a [`BridgeMesh`] names its piece; the
/// comments say how its coordinates (u, v), both in metres, run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BridgePiece {
    /// The deck's top beside and under the road: u along the bridge's
    /// centre line, v across from it.
    DeckTop,
    /// The deck's sides: u along that side's own edge; v up from the deck's
    /// bottom edge, on a stone bridge ([`Bridge::level_courses`]) the
    /// package height.
    DeckSide,
    /// The faces at the deck's two ends: u goes on round the corner from
    /// the left side, v as on the sides.
    DeckEnd,
    /// The deck's underside, as [`Self::DeckTop`].
    Underside,
    /// A solid parapet. Its sides: u along, starting as the deck's side
    /// does there, v up from its foot (stone: the package height); its top:
    /// u along, v across.
    Parapet,
    /// A thin rail: u along it, v around it.
    Rail,
    /// A railing's post: u up along it, v around it.
    Post,
    /// Piers and abutments: u around them, v the package height; their
    /// tops and bottoms: along and across the bridge.
    Pier,
    Abutment,
    /// An arch's side walls: u as the deck's side above, v the package
    /// height.
    ArchWall,
    /// An arch's underside: u across the bridge, v along the arch.
    ArchUnderside,
    /// Truss chords, posts and diagonals: u along the member, v around it.
    Truss,
    /// A suspension bridge's towers: u up along them, v around them.
    Tower,
    /// Its main cables and hangers: u along, v around.
    Cable,
    /// A covered bridge's board walls: u along the bridge, v up.
    Boards,
    /// Its posts: u up along them, v around them.
    CoveredPost,
    /// Its roof, from above and below: u along the eave, v up the slope.
    Roof,
}

impl BridgePiece {
    pub const ALL: &'static [Self] = &[
        Self::DeckTop,
        Self::DeckSide,
        Self::DeckEnd,
        Self::Underside,
        Self::Parapet,
        Self::Rail,
        Self::Post,
        Self::Pier,
        Self::Abutment,
        Self::ArchWall,
        Self::ArchUnderside,
        Self::Truss,
        Self::Tower,
        Self::Cable,
        Self::Boards,
        Self::CoveredPost,
        Self::Roof,
    ];

    /// The part it belongs to (its colour without textures).
    pub fn part(self) -> BridgePart {
        match self {
            Self::DeckTop | Self::DeckSide | Self::DeckEnd | Self::Underside => BridgePart::Deck,
            Self::Parapet | Self::Rail | Self::Post | Self::Boards => BridgePart::Railing,
            Self::Pier => BridgePart::Pier,
            Self::Abutment => BridgePart::Abutment,
            Self::ArchWall | Self::ArchUnderside => BridgePart::Arch,
            Self::Truss | Self::Tower | Self::Cable | Self::CoveredPost => BridgePart::Frame,
            Self::Roof => BridgePart::Roof,
        }
    }

    /// The material this piece is made of on a bridge the map gives
    /// `bridge` ([`Bridge::material`]): the bridge's own, except thin rails
    /// and cables, which nobody builds of concrete or stone, and the massive
    /// piers and abutments of steel and wooden bridges (concrete). A
    /// [`Self::Roof`] is wood here and takes the region's roof covering
    /// where there is one.
    pub fn material(self, bridge: BridgeMaterial) -> BridgeMaterial {
        use BridgeMaterial::{Concrete, Steel, Stone, Wood};
        match (self, bridge) {
            (Self::Rail | Self::Post | Self::Truss, Concrete | Stone) => Steel,
            (Self::Tower, Concrete) => Steel,
            (Self::Cable, _) => Steel,
            // A block of 1.4 m and one in the ground: never timber or
            // steel sheet.
            (Self::Pier | Self::Abutment, Steel | Wood) => Concrete,
            (Self::Boards | Self::CoveredPost, Concrete | Stone) => Wood,
            (Self::Roof, _) => Wood,
            _ => bridge,
        }
    }
}

/// Triangles of a bridge: per vertex its position, normal, texture
/// coordinates in metres (one unit = 1 m), part and piece. Neighbouring
/// faces share their vertices where normal and coordinates are the same.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BridgeMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub parts: Vec<BridgePart>,
    pub pieces: Vec<BridgePiece>,
    /// Metres from the edge of its piece that is set off: a deck side's
    /// bottom, an arch's line (square to it), a parapet's top; [`NO_EDGE`]
    /// on all other pieces.
    pub edges: Vec<f32>,
    pub indices: Vec<u32>,
}

/// A vertex of a piece without a set-off edge ([`BridgeMesh::edges`]).
pub const NO_EDGE: f32 = -1.0;

/// Kerb beyond the carriageway on each side of the deck (m).
pub const KERB_M: f32 = 0.6;
/// The deck top lies this far below the road strip (which is drawn 2 cm
/// above the road height), so the strip stays visible on it.
pub const DECK_TOP_BELOW_M: f32 = 0.01;
pub const PARAPET_H_M: f32 = 0.9;
pub const PARAPET_T_M: f32 = 0.35;
pub const RAIL_H_M: f32 = 1.1;
/// Piers and abutments reach this far into the ground.
pub const FOUNDATION_M: f32 = 0.6;

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(a: V3) -> V3 {
    let l = dot(a, a).sqrt();
    if l < 1e-9 {
        [0.0, 1.0, 0.0]
    } else {
        scale(a, 1.0 / l)
    }
}

/// Bends up to this sharp are drawn smooth (shared normals, mitred
/// members); a sharper one stays an edge (cosine of 30°).
const CREASE_COS: f32 = 0.866;

/// A vertex to come: position, normal, texture coordinates.
type Vertex = (V3, V3, [f32; 2]);

/// How the coordinate v of a [`Member`] runs.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Courses {
    /// Around the member (rails, posts, beams, cables).
    Around,
    /// An upright wall: up from its foot, following its slope.
    Follow,
    /// An upright wall: the package height, level on a slope too.
    Level,
}

/// A member of rectangular section swept along a line ([`BridgeMesh::sweep`]).
#[derive(Debug, Clone, Copy)]
struct Member {
    /// Across and up (m).
    w: f32,
    h: f32,
    courses: Courses,
    piece: BridgePiece,
    /// u at the line's start.
    u0: f32,
    /// An upright wall's outer side is its right one (its top's v starts
    /// there).
    outer_right: bool,
    /// Whether the start's and the end's face are drawn (`false`: hidden
    /// in another member).
    caps: [bool; 2],
}

impl Member {
    fn new(piece: BridgePiece, w: f32, h: f32, u0: f32) -> Self {
        Self {
            w,
            h,
            courses: Courses::Around,
            piece,
            u0,
            outer_right: true,
            caps: [true, true],
        }
    }
}

/// One straight stretch of a [`Member`].
struct Stretch {
    from: V3,
    axis: V3,
    side: V3,
    up: V3,
    /// The horizontal direction (the axis itself where it is upright).
    flat: V3,
    len: f32,
}

impl BridgeMesh {
    fn vertex(&mut self, (p, n, uv): Vertex, piece: BridgePiece) -> u32 {
        self.positions.push(p);
        self.normals.push(n);
        self.uvs.push(uv);
        self.parts.push(piece.part());
        self.pieces.push(piece);
        self.edges.push(NO_EDGE);
        (self.positions.len() - 1) as u32
    }

    /// The two triangles of the quad a, b, c, d (vertices around its edge),
    /// wound to face its normals.
    fn face(&mut self, [a, b, c, d]: [u32; 4]) {
        let p = |i: u32| self.positions[i as usize];
        let n = [a, b, c, d]
            .iter()
            .fold([0.0; 3], |s, &i| add(s, self.normals[i as usize]));
        if dot(cross(sub(p(b), p(a)), sub(p(c), p(a))), n) >= 0.0 {
            self.indices.extend([a, b, c, a, c, d]);
        } else {
            self.indices.extend([a, c, b, a, d, c]);
        }
    }

    /// A flat quad (a, b, c, d around its edge) facing `normal`.
    fn quad(&mut self, q: [V3; 4], normal: V3, uv: [[f32; 2]; 4], piece: BridgePiece) {
        let v = [0, 1, 2, 3].map(|k| self.vertex((q[k], normal, uv[k]), piece));
        self.face(v);
    }

    /// The next quad of a band: from the row `a` (or the vertices `last` of
    /// the quad before it) to the row `b`; returns `b`'s vertices.
    fn band(
        &mut self,
        last: Option<[u32; 2]>,
        a: [Vertex; 2],
        b: [Vertex; 2],
        piece: BridgePiece,
    ) -> [u32; 2] {
        let a = last.unwrap_or_else(|| a.map(|v| self.vertex(v, piece)));
        let b = b.map(|v| self.vertex(v, piece));
        self.face([a[0], a[1], b[1], b[0]]);
        b
    }

    /// A straight member from `a` to `b` (both on its centre line).
    fn beam(&mut self, a: V3, b: V3, member: Member) {
        self.sweep(&[a, b], member);
    }

    /// A member along the centre line `line`: one closed body, its section
    /// cut on the bisector at every bend, so no end faces hide inside it.
    /// At a bend sharper than [`CREASE_COS`], or where a stretch is too
    /// short for the cut, two bodies with end faces meet instead.
    fn sweep(&mut self, line: &[V3], m: Member) {
        let mut stretches: Vec<Stretch> = Vec::with_capacity(line.len());
        let Some(&first) = line.first() else {
            return;
        };
        let mut from = first;
        for &to in &line[1..] {
            let d = sub(to, from);
            let len = dot(d, d).sqrt();
            if len < 1e-4 {
                continue;
            }
            let axis = scale(d, 1.0 / len);
            let up0 = if axis[1].abs() > 0.95 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 1.0, 0.0]
            };
            let side = norm(cross(axis, up0));
            stretches.push(Stretch {
                from,
                axis,
                side,
                up: norm(cross(side, axis)),
                flat: if axis[0].hypot(axis[2]) > 1e-3 {
                    norm([axis[0], 0.0, axis[2]])
                } else {
                    axis
                },
                len,
            });
            from = to;
        }
        let end = from;
        let n = stretches.len();
        if n == 0 {
            return;
        }
        let upright = m.courses != Courses::Around;
        // The section's corners: bottom left, bottom right, top right, top
        // left; square to a stretch's axis …
        let square = |p: V3, s: &Stretch| {
            [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0f32)].map(|(i, j)| {
                add(
                    add(p, scale(s.side, i * m.w / 2.0)),
                    scale(s.up, j * m.h / 2.0),
                )
            })
        };
        // … or cut where stretches `k - 1` and `k` meet: on their bisector,
        // for an upright wall on the vertical plane through it (so its
        // courses are not squeezed where the slope changes).
        let mitre = |k: usize| {
            let (s, t) = (&stretches[k - 1], &stretches[k]);
            let plane = if upright {
                norm(add(s.flat, t.flat))
            } else {
                norm(add(s.axis, t.axis))
            };
            let cut = |q: V3, s: &Stretch| {
                let off = dot(sub(q, t.from), plane) / dot(s.axis, plane);
                sub(q, scale(s.axis, off))
            };
            let (a, b) = (square(t.from, s), square(t.from, t));
            [0, 1, 2, 3].map(|c| scale(add(cut(a[c], s), cut(b[c], t)), 0.5))
        };
        // Joint k: between stretches k - 1 and k.
        let mut joined: Vec<bool> = (0..=n)
            .map(|k| {
                k > 0 && k < n && {
                    let (s, t) = (&stretches[k - 1], &stretches[k]);
                    dot(s.axis, t.axis) >= CREASE_COS
                        && dot(s.side, t.side) >= CREASE_COS
                        && dot(s.flat, t.flat) >= CREASE_COS
                }
            })
            .collect();
        // The section at both ends of every stretch.
        let rings = loop {
            let rings: Vec<[[V3; 4]; 2]> = stretches
                .iter()
                .enumerate()
                .map(|(k, s)| {
                    let to = stretches.get(k + 1).map_or(end, |t| t.from);
                    [(k, s.from), (k + 1, to)]
                        .map(|(j, p)| if joined[j] { mitre(j) } else { square(p, s) })
                })
                .collect();
            // Stretches too short for the cuts at their ends.
            let folded: Vec<usize> = (0..n)
                .filter(|&k| {
                    let (s, [a, b]) = (&stretches[k], &rings[k]);
                    (joined[k] || joined[k + 1])
                        && (0..4).any(|c| dot(sub(b[c], a[c]), s.axis) < 0.2 * s.len)
                })
                .collect();
            if folded.is_empty() {
                break rings;
            }
            for k in folded {
                (joined[k], joined[k + 1]) = (false, false);
            }
        };
        // The four long faces: two corners, the outward normal, v at both
        // corners (upright walls' sides: below).
        let (w, h) = (m.w, m.h);
        let top = |corner_right: bool| {
            if corner_right == m.outer_right {
                0.0
            } else {
                w
            }
        };
        // (corners, normal: side or up and its sign, v)
        let faces: [([usize; 2], bool, f32, [f32; 2]); 4] = match m.courses {
            Courses::Around => [
                ([0, 3], true, -1.0, [0.0, h]),
                ([3, 2], false, 1.0, [h, h + w]),
                ([2, 1], true, 1.0, [h + w, 2.0 * h + w]),
                ([1, 0], false, -1.0, [2.0 * h + w, 2.0 * (h + w)]),
            ],
            Courses::Follow | Courses::Level => {
                let base = if m.courses == Courses::Follow { h } else { 0.0 };
                [
                    ([0, 3], true, -1.0, [0.0, h]),
                    ([3, 2], false, 1.0, [base + top(false), base + top(true)]),
                    ([1, 2], true, 1.0, [0.0, h]),
                    ([0, 1], false, -1.0, [-top(false), -top(true)]),
                ]
            }
        };
        for (corners, is_side, sign, v) in faces {
            let wall = upright && is_side;
            let normal = |s: &Stretch| scale(if is_side { s.side } else { s.up }, sign);
            let mut last: Option<([u32; 2], f32)> = None;
            // u at the current stretch's start point.
            let mut start = m.u0;
            for k in 0..n {
                let s = &stretches[k];
                let cos = dot(s.axis, s.flat);
                let row = rings[k].map(|r| corners.map(|c| r[c]));
                // Metres along the stretch from its start point: on a wall
                // per corner, measured level or along the slope; else along
                // the axis, the mean of the face's two edges.
                let along = |p: [V3; 2]| {
                    if wall {
                        let per = if m.courses == Courses::Level {
                            1.0
                        } else {
                            cos
                        };
                        p.map(|q| dot(sub(q, s.from), s.flat) / per)
                    } else {
                        let t = p.map(|q| dot(sub(q, s.from), s.axis));
                        [(t[0] + t[1]) / 2.0; 2]
                    }
                };
                if !joined[k] {
                    last = None;
                }
                let first = along(row[0]);
                if let Some((_, u)) = last {
                    start = u - (first[0] + first[1]) / 2.0;
                }
                let v_at = |p: [V3; 2], cut: bool| {
                    if !wall {
                        v
                    } else if m.courses == Courses::Level {
                        [p[0][1], p[1][1]]
                    } else if cut {
                        [0.0, p[1][1] - p[0][1]]
                    } else {
                        [0.0, h / cos]
                    }
                };
                let normal_at = |j: usize| {
                    if joined[j] {
                        norm(add(normal(&stretches[j - 1]), normal(&stretches[j])))
                    } else {
                        normal(s)
                    }
                };
                let vertices = |e: usize| {
                    let (t, v) = (along(row[e]), v_at(row[e], joined[k + e]));
                    let nrm = normal_at(k + e);
                    [0, 1].map(|c| (row[e][c], nrm, [start + t[c], v[c]]))
                };
                let (a, b) = (vertices(0), vertices(1));
                let ids = self.band(last.map(|l| l.0), a, b, m.piece);
                last = Some((ids, (b[0].2[0] + b[1].2[0]) / 2.0));
                start += if wall && m.courses == Courses::Level {
                    s.len * cos
                } else {
                    s.len
                };
            }
        }
        // The end faces.
        let mut u = m.u0;
        for (k, s) in stretches.iter().enumerate() {
            for (e, &ring) in rings[k].iter().enumerate() {
                if joined[k + e] || (k + e == 0 && !m.caps[0]) || (k + e == n && !m.caps[1]) {
                    continue;
                }
                let foot = |c: usize| {
                    if m.courses == Courses::Level {
                        ring[c][1]
                    } else {
                        0.0
                    }
                };
                let u = u + e as f32 * s.len;
                self.quad(
                    ring,
                    scale(s.axis, if e == 0 { -1.0 } else { 1.0 }),
                    [
                        [u, foot(0)],
                        [u + w, foot(1)],
                        [u + w, foot(1) + h],
                        [u, foot(0) + h],
                    ],
                    m.piece,
                );
            }
            u += s.len;
        }
    }

    /// An upright box: footprint corners (x, z) from `bottom` to `top`; u
    /// around it from `u0`, v the height.
    fn block(&mut self, c: [[f32; 2]; 4], [bottom, top]: [f32; 2], u0: f32, piece: BridgePiece) {
        let mid = [
            c.iter().map(|p| p[0]).sum::<f32>() / 4.0,
            c.iter().map(|p| p[1]).sum::<f32>() / 4.0,
        ];
        let length = |i: usize| {
            let (p, q) = (c[i], c[(i + 1) % 4]);
            (q[0] - p[0]).hypot(q[1] - p[1])
        };
        let mut u = u0;
        for i in 0..4 {
            let (p, q) = (c[i], c[(i + 1) % 4]);
            let e = [q[0] - p[0], 0.0, q[1] - p[1]];
            let mut n = norm([e[2], 0.0, -e[0]]);
            let out = [
                (p[0] + q[0]) / 2.0 - mid[0],
                0.0,
                (p[1] + q[1]) / 2.0 - mid[1],
            ];
            if dot(n, out) < 0.0 {
                n = scale(n, -1.0);
            }
            let next = u + length(i);
            self.quad(
                [
                    [p[0], bottom, p[1]],
                    [q[0], bottom, q[1]],
                    [q[0], top, q[1]],
                    [p[0], top, p[1]],
                ],
                n,
                [[u, bottom], [next, bottom], [next, top], [u, top]],
                piece,
            );
            u = next;
        }
        let (a, b) = (length(0), length(1));
        let flat = [[u0, 0.0], [u0 + a, 0.0], [u0 + a, b], [u0, b]];
        for (y, up) in [(top, 1.0), (bottom, -1.0)] {
            self.quad(c.map(|p| [p[0], y, p[1]]), [0.0, up, 0.0], flat, piece);
        }
    }
}

/// Cross-section frame at a deck point: centre, right (horizontal, unit).
pub(crate) fn frame(points: &[[f32; 3]], i: usize) -> (V3, V3) {
    let n = points.len();
    let (a, b) = (points[i.saturating_sub(1)], points[(i + 1).min(n - 1)]);
    let d = norm([b[0] - a[0], 0.0, b[2] - a[2]]);
    (points[i], [-d[2], 0.0, d[0]])
}

/// The truss sides and a covered bridge's posts and walls stand this far
/// inside the deck's edge (their centre line; m).
pub const TRUSS_INSET_M: f32 = 0.15;
/// A covered bridge's walls (posts to the eaves; m).
pub const COVERED_WALL_M: f32 = 2.6;

/// A suspension bridge's towers stand at these fractions of its length,
/// 0.2 m outside the deck's edge, 0.6 m square.
pub const SUSPENSION_TOWERS_AT: [f32; 2] = [0.08, 0.92];

/// The height of a suspension bridge's towers above the deck (m).
pub fn suspension_tower_m(len: f32) -> f32 {
    (len / 6.0).clamp(6.0, 30.0)
}

/// The height of a truss of a deck `len` metres long (m).
pub fn truss_height(len: f32) -> f32 {
    (len / 8.0).clamp(2.5, 7.0)
}

/// The deck's bottom at `along` metres (m).
pub fn deck_bottom(b: &Bridge, along: f32) -> f32 {
    b.at(along).0[1] - DECK_TOP_BELOW_M - b.deck_m
}

/// One side of the deck: its top edge as drawn, the texture coordinate u
/// along it and its smooth normals.
struct DeckSide {
    /// The edge's points (one per deck point), at the deck's top.
    edge: Vec<V3>,
    /// Metres along the edge at each point: level on a bridge with level
    /// courses, else along its slope.
    u: Vec<f32>,
    /// Per stretch between two points: the normals at its start and end
    /// (the same at a joint unless it is sharper than [`CREASE_COS`]).
    normals: Vec<[V3; 2]>,
    /// Deck metres at each point ([`Bridge::length_m`]'s measure).
    along: Vec<f32>,
}

impl DeckSide {
    fn new(b: &Bridge, side: f32, along: &[f32], u0: f32) -> Self {
        let n = b.points.len();
        let half = b.width_m / 2.0 + KERB_M;
        let frames: Vec<(V3, V3)> = (0..n).map(|i| frame(&b.points, i)).collect();
        let edge: Vec<V3> = frames
            .iter()
            .map(|(c, r)| {
                add(
                    add(*c, scale(*r, side * half)),
                    [0.0, -DECK_TOP_BELOW_M, 0.0],
                )
            })
            .collect();
        let mut u = vec![u0; n];
        // Each stretch's own normal: square to the wall as drawn, outwards.
        let mut walls = Vec::with_capacity(n - 1);
        for i in 0..n - 1 {
            let d = sub(edge[i + 1], edge[i]);
            let flat = d[0].hypot(d[2]);
            u[i + 1] = u[i]
                + if b.level_courses() {
                    flat
                } else {
                    flat.hypot(d[1])
                };
            let out = scale(frames[i].1, side);
            walls.push(if flat < 1e-4 {
                out
            } else {
                let w = [-d[2] / flat, 0.0, d[0] / flat];
                if dot(w, out) < 0.0 { scale(w, -1.0) } else { w }
            });
        }
        let joint = |i: usize, own: V3| {
            if i == 0 || i == n - 1 || dot(walls[i - 1], walls[i]) < CREASE_COS {
                own
            } else {
                norm(add(walls[i - 1], walls[i]))
            }
        };
        let normals = walls
            .iter()
            .enumerate()
            .map(|(i, &w)| [joint(i, w), joint(i + 1, w)])
            .collect();
        Self {
            edge,
            u,
            normals,
            along: along.to_vec(),
        }
    }

    /// The stretch `along` metres along the deck and the place in it (0–1).
    fn at(&self, along: f32) -> (usize, f32) {
        let last = self.along.len() - 2;
        let i = (0..last)
            .find(|&i| self.along[i + 1] >= along)
            .unwrap_or(last);
        let len = self.along[i + 1] - self.along[i];
        let t = if len > 1e-6 {
            ((along - self.along[i]) / len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (i, t)
    }

    fn u_at(&self, along: f32) -> f32 {
        let (i, t) = self.at(along);
        self.u[i] + (self.u[i + 1] - self.u[i]) * t
    }

    fn normal_at(&self, along: f32) -> V3 {
        let (i, t) = self.at(along);
        let [a, b] = self.normals[i];
        norm(add(scale(a, 1.0 - t), scale(b, t)))
    }
}

/// Where a bridge's textures start (m along it): from its way and edge, so
/// that two bridges beside each other do not look alike and the same
/// bridge always looks the same.
fn texture_start(b: &Bridge) -> f32 {
    let h = (b.osm_way as u64 ^ b.edge.0.rotate_left(32)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    // 0 – 15.9 m in steps of 1/16 m.
    (h >> 56) as f32 / 16.0
}

/// The geometry of a bridge (see [`BridgePiece`] for its pieces and their
/// texture coordinates). The coordinates follow [`Bridge::material`]
/// ([`Bridge::level_courses`]): a caller that draws the bridge in another
/// material sets it before.
pub fn bridge_mesh(b: &Bridge) -> BridgeMesh {
    let mut m = BridgeMesh::default();
    let n = b.points.len();
    if n < 2 {
        return m;
    }
    let half = b.width_m / 2.0 + KERB_M;
    let up = [0.0, 1.0, 0.0];
    let u0 = texture_start(b);
    let level = b.level_courses();
    // Metres along the centre line: level (the railings' and piers'
    // measure) and along its slope (the texture's).
    let mut along = vec![0.0f32; n];
    let mut centre_u = vec![u0; n];
    for i in 1..n {
        let d = sub(b.points[i], b.points[i - 1]);
        let flat = d[0].hypot(d[2]);
        along[i] = along[i - 1] + flat;
        centre_u[i] = centre_u[i - 1] + flat.hypot(d[1]);
    }
    let sides = [
        DeckSide::new(b, -1.0, &along, u0),
        DeckSide::new(b, 1.0, &along, u0),
    ];
    // Deck: top (kerbs and under the road), underside, sides, end caps.
    let bottom = |p: V3| add(p, [0.0, -b.deck_m, 0.0]);
    let (mut tops, mut unders) = (None, None);
    for i in 0..n - 1 {
        let row = |j: usize, dy: f32, normal: V3| {
            [(0usize, -half), (1, half)].map(|(k, v)| {
                let p = add(sides[k].edge[j], [0.0, dy, 0.0]);
                (p, normal, [centre_u[j], v])
            })
        };
        let (a, c) = (row(i, 0.0, up), row(i + 1, 0.0, up));
        tops = Some(m.band(tops, a, c, BridgePiece::DeckTop));
        let down = [0.0, -1.0, 0.0];
        let (a, c) = (row(i, -b.deck_m, down), row(i + 1, -b.deck_m, down));
        unders = Some(m.band(unders, a, c, BridgePiece::Underside));
    }
    // v of a point of a side's top and bottom edge.
    let side_v = |top: V3| {
        if level {
            [top[1], top[1] - b.deck_m]
        } else {
            [b.deck_m, 0.0]
        }
    };
    for s in &sides {
        let mut last = None;
        for i in 0..n - 1 {
            let row = |j: usize, normal: V3| {
                let (top, v) = (s.edge[j], side_v(s.edge[j]));
                [
                    (top, normal, [s.u[j], v[0]]),
                    (bottom(top), normal, [s.u[j], v[1]]),
                ]
            };
            let [a, c] = s.normals[i];
            let ids = m.band(last, row(i, a), row(i + 1, c), BridgePiece::DeckSide);
            let smooth = s.normals.get(i + 1).is_some_and(|next| next[0] == c);
            last = smooth.then_some(ids);
        }
    }
    for i in 0..m.edges.len() {
        if m.pieces[i] == BridgePiece::DeckSide {
            // The band's rows: the top edge, the bottom one.
            m.edges[i] = if i % 2 == 0 { b.deck_m } else { 0.0 };
        }
    }
    for (i, s) in [(0usize, -1.0f32), (n - 1, 1.0)] {
        let (c0, c1) = (
            b.points[i.saturating_sub(1).min(n - 2)],
            b.points[(i + 1).min(n - 1).max(1)],
        );
        let dir = norm([c1[0] - c0[0], 0.0, c1[2] - c0[2]]);
        let (l, r) = (sides[0].edge[i], sides[1].edge[i]);
        let (u, [t, f]) = (sides[0].u[i], side_v(l));
        let round = u + s * 2.0 * half;
        m.quad(
            [l, r, bottom(r), bottom(l)],
            scale(dir, s),
            [[u, t], [round, t], [round, f], [u, f]],
            BridgePiece::DeckEnd,
        );
        let at = m.edges.len() - 4;
        m.edges[at..].copy_from_slice(&[b.deck_m, b.deck_m, 0.0, 0.0]);
    }
    // Parapets or railings on both edges, along their runs (cut back at
    // junctions by the builder, [`Bridge::rails`]).
    let lift = |p: V3, dy: f32| add(p, [0.0, dy - DECK_TOP_BELOW_M, 0.0]);
    for (side, deck_side) in sides.iter().enumerate() {
        // The runs [`Bridge::rail_lines`] makes a line of.
        let runs: Vec<[f32; 2]> = b
            .rail_runs(side)
            .into_iter()
            .filter(|r| r[1] - r[0] >= 1e-3)
            .collect();
        match b.railing {
            Railing::Parapet => {
                for (line, run) in b.rail_lines(side, PARAPET_T_M / 2.0).iter().zip(&runs) {
                    let line: Vec<V3> = line.iter().map(|&p| lift(p, PARAPET_H_M / 2.0)).collect();
                    let from = m.edges.len();
                    m.sweep(
                        &line,
                        Member {
                            courses: if level {
                                Courses::Level
                            } else {
                                Courses::Follow
                            },
                            outer_right: side == 1,
                            ..Member::new(
                                BridgePiece::Parapet,
                                PARAPET_T_M,
                                PARAPET_H_M,
                                deck_side.u_at(run[0]),
                            )
                        },
                    );
                    for i in from..m.edges.len() {
                        let p = m.positions[i];
                        let y = b.deck_near(p[0], p[2]).map_or(p[1], |(_, y)| y);
                        let top = p[1] - y > PARAPET_H_M / 2.0;
                        m.edges[i] = if top { 0.0 } else { PARAPET_H_M };
                    }
                }
            }
            Railing::Rail => {
                for (line, run) in b.rail_lines(side, 0.1).iter().zip(&runs) {
                    for h in [RAIL_H_M, RAIL_H_M * 0.5] {
                        let line: Vec<V3> = line.iter().map(|&p| lift(p, h)).collect();
                        let u = deck_side.u_at(run[0]);
                        m.sweep(&line, Member::new(BridgePiece::Rail, 0.07, 0.07, u));
                    }
                }
                let off = if side == 0 { -1.0 } else { 1.0 } * (half - 0.1);
                for [from, to] in runs {
                    let len = to - from;
                    let posts = (len / 2.0).ceil().max(1.0) as usize;
                    for k in 0..=posts {
                        let s = from + len * k as f32 / posts as f32;
                        let foot = lift(b.side_point(s, off), 0.0);
                        m.beam(
                            foot,
                            add(foot, [0.0, RAIL_H_M, 0.0]),
                            Member {
                                // Its foot stands on the deck (a run's end
                                // posts may stand half over the deck's end).
                                caps: [k == 0 || k == posts, true],
                                ..Member::new(BridgePiece::Post, 0.08, 0.08, u0 + s)
                            },
                        );
                    }
                }
            }
        }
    }
    // Abutments: blocks at both ends, from the deck bottom into the ground.
    let len = along[n - 1];
    for (k, s) in [(0usize, 0.0f32), (1, len)] {
        let (c, d) = b.at(s);
        let r = [-d[1], d[0]];
        let into = if k == 0 { -1.0 } else { 1.0 };
        let (l0, l1) = (s - into * 1.2, s + into * 1.0);
        let p = |along_off: f32, side: f32| {
            let t = along_off - s;
            [
                c[0] + d[0] * t + r[0] * side * (half + 0.3),
                c[2] + d[1] * t + r[1] * side * (half + 0.3),
            ]
        };
        let top = c[1] - DECK_TOP_BELOW_M - b.deck_m;
        let foot = b.abutment_foot_y[k] - FOUNDATION_M;
        if top - foot > 0.1 {
            m.block(
                [p(l0, -1.0), p(l1, -1.0), p(l1, 1.0), p(l0, 1.0)],
                [foot, top],
                u0 + s,
                BridgePiece::Abutment,
            );
        }
    }
    // Piers.
    for pier in &b.piers {
        let (c, d) = b.at(pier.along_m);
        let r = [-d[1], d[0]];
        let (hl, hw) = (0.7f32, (half * 0.75).max(1.0));
        let p = |a: f32, w: f32| [c[0] + d[0] * a + r[0] * w, c[2] + d[1] * a + r[1] * w];
        let top = deck_bottom(b, pier.along_m);
        let foot = pier.foot_y - FOUNDATION_M;
        if top - foot > 0.1 {
            m.block(
                [p(-hl, -hw), p(hl, -hw), p(hl, hw), p(-hl, hw)],
                [foot, top],
                u0 + pier.along_m,
                BridgePiece::Pier,
            );
        }
    }
    arches(&mut m, b, &sides);
    // Structure above the deck.
    match b.structure {
        BridgeStructure::Truss => truss(&mut m, b, u0),
        BridgeStructure::Suspension => suspension(&mut m, b, u0),
        BridgeStructure::Covered => covered(&mut m, b, u0),
        BridgeStructure::Beam | BridgeStructure::Arch => {}
    }
    m
}

/// Arches: spandrel walls on both faces and the arch underside.
fn arches(m: &mut BridgeMesh, b: &Bridge, sides: &[DeckSide; 2]) {
    let half = b.width_m / 2.0 + KERB_M;
    // Per side: u where the arch before ended.
    let mut ended: [Option<(f32, f32)>; 2] = [None, None];
    for a in &b.arches {
        let span = (a.to_m - a.from_m).max(0.1);
        let steps = ((span / 1.0).ceil() as usize).clamp(8, 48);
        let at = |j: usize| {
            let f = j as f32 / steps as f32;
            let s = a.from_m + span * f;
            let (c, d) = b.at(s);
            (s, c, [-d[1], 0.0, d[0]], a.underside_y(f))
        };
        let point = |c: V3, r: V3, side: f32, y: f32| {
            let h = add(c, scale(r, side * half));
            [h[0], y, h[2]]
        };
        for (k, side) in [(0usize, -1.0f32), (1, 1.0)] {
            // On from the arch before, else as the deck's side above.
            let mut u = match ended[k] {
                Some((s, u)) if (s - a.from_m).abs() < 0.01 => u,
                _ => sides[k].u_at(a.from_m),
            };
            let mut last = None;
            for j in 0..steps {
                let ((s0, c0, r0, y0), (s1, c1, r1, y1)) = (at(j), at(j + 1));
                let (t0, t1) = (deck_bottom(b, s0), deck_bottom(b, s1));
                let (p, q) = (point(c0, r0, side, y0), point(c1, r1, side, y1));
                let u1 = u + (q[0] - p[0]).hypot(q[2] - p[2]);
                if t0 > y0 + 0.01 || t1 > y1 + 0.01 {
                    let row = |p: V3, s: f32, t: f32, u: f32| {
                        let nrm = sides[k].normal_at(s);
                        [(p, nrm, [u, p[1]]), ([p[0], t, p[2]], nrm, [u, t])]
                    };
                    let rows = (row(p, s0, t0, u), row(q, s1, t1, u1));
                    let old = last;
                    let ids = m.band(last, rows.0, rows.1, BridgePiece::ArchWall);
                    // The deck's bottom edge, square to this step's line.
                    let square = u1 - u;
                    let square = square / square.hypot(q[1] - p[1]).max(1e-6);
                    for (id, high) in [(ids[1] - 2, t0 - p[1]), (ids[1], t1 - q[1])] {
                        let high = high.max(0.0) * square;
                        // Shared with the step before: between both.
                        m.edges[id as usize] = match (old, id == ids[1]) {
                            (Some(_), false) => (m.edges[id as usize] + high) / 2.0,
                            _ => high,
                        };
                        m.edges[id as usize - 1] = 0.0;
                    }
                    last = Some(ids);
                } else {
                    last = None;
                }
                u = u1;
            }
            ended[k] = Some((a.to_m, u));
        }
        // Underside of the arch, facing down and in.
        let mut v = 0.0;
        for j in 0..steps {
            let ((_, c0, r0, y0), (_, c1, r1, y1)) = (at(j), at(j + 1));
            let d = [c1[0] - c0[0], y1 - y0, c1[2] - c0[2]];
            let v1 = v + dot(d, d).sqrt();
            let mut nrm = norm(cross(r0, norm(d)));
            if nrm[1] > 0.0 {
                nrm = scale(nrm, -1.0);
            }
            m.quad(
                [
                    point(c0, r0, -1.0, y0),
                    point(c0, r0, 1.0, y0),
                    point(c1, r1, 1.0, y1),
                    point(c1, r1, -1.0, y1),
                ],
                nrm,
                [[-half, v], [half, v], [half, v1], [-half, v1]],
                BridgePiece::ArchUnderside,
            );
            v = v1;
        }
    }
}

/// The truss sides stand on the railings' line and follow their runs: cut
/// back at junctions with them (decision 2026-12-20: no wall on a road
/// surface, [`crate::bridge_clip`]).
fn truss(m: &mut BridgeMesh, b: &Bridge, u0: f32) {
    let half = b.width_m / 2.0 + KERB_M;
    let h = truss_height(b.length_m());
    let member = |w: f32, u: f32| Member::new(BridgePiece::Truss, w, w, u);
    for (si, side) in [(0usize, -1.0f32), (1, 1.0)] {
        for [from, to] in b.rail_runs(si) {
            let run = to - from;
            if run < 1e-3 {
                continue;
            }
            let bays = (run / h).round().max(1.0) as usize;
            let u = |k: usize| u0 + from + run * k as f32 / bays as f32;
            let nodes: Vec<V3> = (0..=bays)
                .map(|k| {
                    b.side_point(
                        from + run * k as f32 / bays as f32,
                        side * (half - TRUSS_INSET_M),
                    )
                })
                .collect();
            let node = |k: usize, top: bool| add(nodes[k], [0.0, if top { h } else { 0.0 }, 0.0]);
            for top in [true, false] {
                let chord: Vec<V3> = (0..=bays).map(|k| node(k, top)).collect();
                m.sweep(&chord, member(0.3, u(0)));
            }
            // The posts and diagonals end inside the chords; only the end
            // posts reach half their width past the chords' ends.
            for k in 0..=bays {
                m.beam(
                    node(k, false),
                    node(k, true),
                    Member {
                        caps: [k == 0 || k == bays; 2],
                        ..member(0.25, u(k))
                    },
                );
            }
            for k in 0..bays {
                let (a, c) = if k % 2 == 0 {
                    (node(k, false), node(k + 1, true))
                } else {
                    (node(k, true), node(k + 1, false))
                };
                m.beam(
                    a,
                    c,
                    Member {
                        caps: [false; 2],
                        ..member(0.2, u(k))
                    },
                );
            }
        }
    }
}

/// A suspension bridge's towers, main cables and hangers.
fn suspension(m: &mut BridgeMesh, b: &Bridge, u0: f32) {
    let half = b.width_m / 2.0 + KERB_M;
    let len = b.length_m();
    let tower = suspension_tower_m(len);
    let ends = SUSPENSION_TOWERS_AT.map(|f| len * f);
    for side in [-1.0f32, 1.0] {
        let beside = |s: f32, dy: f32| {
            let (c, d) = b.at(s);
            let r = [-d[1], 0.0, d[0]];
            add(add(c, scale(r, side * (half + 0.2))), [0.0, dy, 0.0])
        };
        for &s in &ends {
            m.beam(
                beside(s, -b.deck_m),
                beside(s, tower),
                Member::new(BridgePiece::Tower, 0.6, 0.6, u0 + s),
            );
        }
        // The main cable sags to just above the deck in the middle.
        let segs = 16;
        let s_at = |j: usize| ends[0] + (ends[1] - ends[0]) * (j as f32 / segs as f32);
        let cable = |j: usize| {
            let u = j as f32 / segs as f32;
            let sag = tower * (1.0 - 4.0 * u * (1.0 - u)) + 1.0;
            beside(s_at(j), sag.min(tower))
        };
        let line: Vec<V3> = (0..=segs).map(cable).collect();
        m.sweep(&line, Member::new(BridgePiece::Cable, 0.12, 0.12, u0));
        for (j, &p) in line.iter().enumerate().take(segs) {
            let deck = b.at(s_at(j)).0[1];
            if p[1] - deck > 0.5 {
                m.beam(
                    [p[0], deck, p[2]],
                    p,
                    Member {
                        // Its top ends inside the main cable.
                        caps: [true, false],
                        ..Member::new(BridgePiece::Cable, 0.04, 0.04, u0 + s_at(j))
                    },
                );
            }
        }
    }
}

/// A covered bridge's posts, board walls and gable roof.
fn covered(m: &mut BridgeMesh, b: &Bridge, u0: f32) {
    let half = b.width_m / 2.0 + KERB_M;
    let (wall, roof) = (COVERED_WALL_M, 1.4f32);
    // Posts and board walls along the railings' runs (cut back at
    // junctions with them, [`crate::bridge_clip`]).
    for (si, side) in [(0usize, -1.0f32), (1, 1.0)] {
        let runs: Vec<[f32; 2]> = b
            .rail_runs(si)
            .into_iter()
            .filter(|r| r[1] - r[0] >= 1e-3)
            .collect();
        for &[from, to] in &runs {
            let run = to - from;
            let posts = (run / 3.0).ceil().max(1.0) as usize;
            for k in 0..=posts {
                let s = from + run * k as f32 / posts as f32;
                let foot = b.side_point(s, side * (half - TRUSS_INSET_M));
                m.beam(
                    foot,
                    add(foot, [0.0, wall, 0.0]),
                    Member {
                        caps: [k == 0 || k == posts, true],
                        ..Member::new(BridgePiece::CoveredPost, 0.2, 0.2, u0 + s)
                    },
                );
            }
        }
        // Board walls from the deck to 1.2 m (open above).
        for (line, run) in b.rail_lines(si, TRUSS_INSET_M).iter().zip(&runs) {
            let line: Vec<V3> = line.iter().map(|&p| add(p, [0.0, 0.6, 0.0])).collect();
            m.sweep(
                &line,
                Member {
                    courses: Courses::Follow,
                    outer_right: si == 1,
                    ..Member::new(BridgePiece::Boards, 0.08, 1.2, u0 + run[0])
                },
            );
        }
    }
    // Gable roof: u along the eave, v up the slope.
    let n = b.points.len();
    let reach = half + 0.5;
    let slope = reach.hypot(roof);
    for side in [-1.0f32, 1.0] {
        let rows: Vec<[V3; 2]> = (0..n)
            .map(|i| {
                let (c, r) = frame(&b.points, i);
                [
                    add(add(c, scale(r, side * reach)), [0.0, wall, 0.0]),
                    add(c, [0.0, wall + roof, 0.0]),
                ]
            })
            .collect();
        let normal = |i: usize| {
            let (_, r) = frame(&b.points, i);
            norm(add(scale(r, side * roof), [0.0, reach, 0.0]))
        };
        // Its underside too, so the roof is solid from below.
        for face in [1.0f32, -1.0] {
            let mut u = u0;
            let mut last = None;
            for i in 0..n - 1 {
                let d = sub(rows[i + 1][0], rows[i][0]);
                let u1 = u + dot(d, d).sqrt();
                let row = |j: usize, u: f32| {
                    let nrm = scale(normal(j), face);
                    [(rows[j][0], nrm, [u, 0.0]), (rows[j][1], nrm, [u, slope])]
                };
                last = Some(m.band(last, row(i, u), row(i + 1, u1), BridgePiece::Roof));
                u = u1;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn bridge(structure: BridgeStructure, railing: Railing) -> Bridge {
        Bridge {
            edge: EdgeId(7),
            osm_way: 42,
            structure,
            material: BridgeMaterial::Stone,
            source: BridgeSource::Tagged,
            railing,
            width_m: 5.0,
            deck_m: 0.6,
            // 40 m along +x, rising 1 m, 8 m above ground at 100 m.
            points: (0..=8)
                .map(|i| [i as f32 * 5.0, 108.0 + i as f32 / 8.0, 0.0])
                .collect(),
            abutment_foot_y: [104.0, 104.5],
            piers: vec![Pier {
                along_m: 20.0,
                foot_y: 100.0,
            }],
            arches: vec![],
            rails: None,
        }
    }

    #[test]
    fn section_round_trip_and_codes() {
        let mut t = Bridges::new();
        let mut a = bridge(BridgeStructure::Arch, Railing::Parapet);
        a.arches = vec![Arch {
            from_m: 0.0,
            to_m: 20.0,
            spring_y: 101.0,
            crown_y: 107.0,
        }];
        t.insert(
            TileKey { x: -1, z: 2 },
            vec![a, bridge(BridgeStructure::Covered, Railing::Rail)],
        );
        let mut b = Vec::new();
        write_bridges(&t, &mut b);
        assert_eq!(read_bridges(&b).unwrap(), t);
        assert!(read_bridges(&b[..b.len() - 1]).is_err());
        for s in BridgeStructure::ALL {
            assert_eq!(BridgeStructure::from_code(s.code()), Some(*s));
        }
        assert_eq!(BridgeMaterial::from_code(9), None);
    }

    fn bounds(m: &BridgeMesh, part: BridgePart) -> ([f32; 3], [f32; 3]) {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for (p, q) in m.positions.iter().zip(&m.parts) {
            if *q == part {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        (lo, hi)
    }

    #[test]
    fn beam_bridge_has_deck_parapets_piers_and_abutments() {
        let b = bridge(BridgeStructure::Beam, Railing::Parapet);
        let m = bridge_mesh(&b);
        assert_eq!(m.positions.len(), m.normals.len());
        assert!(m.indices.iter().all(|&i| (i as usize) < m.positions.len()));
        assert_eq!(m.indices.len() % 3, 0);
        // The deck top lies just under the road surface, its bottom a deck
        // thickness lower, as wide as the road plus its kerbs.
        let (lo, hi) = bounds(&m, BridgePart::Deck);
        assert!((hi[1] - (109.0 - DECK_TOP_BELOW_M)).abs() < 1e-3, "{hi:?}");
        assert!(
            (lo[1] - (108.0 - DECK_TOP_BELOW_M - 0.6)).abs() < 1e-3,
            "{lo:?}"
        );
        assert!((hi[2] - (2.5 + KERB_M)).abs() < 1e-3 && (lo[2] + 2.5 + KERB_M).abs() < 1e-3);
        // Parapets stand on the deck edges.
        let (lo, hi) = bounds(&m, BridgePart::Railing);
        assert!(hi[1] > 108.8 + PARAPET_H_M && lo[1] < 108.2);
        assert!(hi[2] > 2.5 + KERB_M - 0.01);
        // The pier reaches from the deck into the ground, abutments too.
        let (lo, hi) = bounds(&m, BridgePart::Pier);
        assert!((lo[1] - (100.0 - FOUNDATION_M)).abs() < 1e-3);
        assert!((hi[1] - deck_bottom(&b, 20.0)).abs() < 1e-3);
        assert!((lo[0] - 19.3).abs() < 1e-3 && (hi[0] - 20.7).abs() < 1e-3);
        let (lo, _) = bounds(&m, BridgePart::Abutment);
        assert!((lo[1] - (104.0 - FOUNDATION_M)).abs() < 1e-3);
        // Flat-shaded quads: unit normals.
        for n in &m.normals {
            assert!((dot(*n, *n) - 1.0).abs() < 1e-3);
        }
    }

    #[test]
    fn faces_point_outwards() {
        // Every triangle's winding agrees with its stored normal.
        for s in BridgeStructure::ALL {
            for r in Railing::ALL {
                let mut b = bridge(*s, *r);
                if *s == BridgeStructure::Arch {
                    b.arches = vec![Arch {
                        from_m: 0.0,
                        to_m: 40.0,
                        spring_y: 102.0,
                        crown_y: 107.2,
                    }];
                }
                let m = bridge_mesh(&b);
                assert!(!m.indices.is_empty());
                for t in m.indices.chunks(3) {
                    let p = |i: u32| m.positions[i as usize];
                    let n = cross(sub(p(t[1]), p(t[0])), sub(p(t[2]), p(t[0])));
                    if dot(n, n) < 1e-10 {
                        continue;
                    }
                    assert!(dot(n, m.normals[t[0] as usize]) >= -1e-4, "{s:?} {r:?}");
                }
            }
        }
    }

    #[test]
    fn arches_span_between_springing_and_deck() {
        let mut b = bridge(BridgeStructure::Arch, Railing::Parapet);
        b.piers.clear();
        b.arches = vec![
            Arch {
                from_m: 0.0,
                to_m: 20.0,
                spring_y: 101.0,
                crown_y: 107.0,
            },
            Arch {
                from_m: 20.0,
                to_m: 40.0,
                spring_y: 101.0,
                crown_y: 107.0,
            },
        ];
        let m = bridge_mesh(&b);
        let (lo, hi) = bounds(&m, BridgePart::Arch);
        assert!((lo[1] - 101.0).abs() < 1e-3, "{lo:?}");
        assert!(hi[1] <= deck_bottom(&b, 40.0) + 1e-3);
        // The crown (middle of the first arch) is at its crown height.
        let crown = m
            .positions
            .iter()
            .zip(&m.parts)
            .filter(|(p, q)| **q == BridgePart::Arch && (p[0] - 10.0).abs() < 0.01)
            .map(|(p, _)| p[1])
            .fold(f32::INFINITY, f32::min);
        assert!((crown - 107.0).abs() < 1e-3, "{crown}");
    }

    #[test]
    fn deck_lookup_and_length() {
        let b = bridge(BridgeStructure::Beam, Railing::Rail);
        assert!((b.length_m() - 40.0).abs() < 1e-4);
        let (d, y) = b.deck_near(10.0, 1.5).unwrap();
        assert!((d - 1.5).abs() < 1e-5 && (y - 108.25).abs() < 1e-4);
        let (p, dir) = b.at(25.0);
        assert!((p[0] - 25.0).abs() < 1e-4 && (dir[0] - 1.0).abs() < 1e-5);
        assert_eq!(b.at(99.0).0, b.points[8]);
    }
}
