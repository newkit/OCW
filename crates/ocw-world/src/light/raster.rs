//! Tiles' shapes made into columns: the far columns of a whole tile (8 m
//! cells) and the near ones of a 125 m block (1 m cells). Things of the
//! neighbour tiles that reach over the border are drawn in too, so a house
//! or a tree on the border is whole on both sides.

use super::columns::{
    BLOCKS_PER_TILE, CELLS, CORNERS, Cell, Columns, CrownCell, GroundKind, Packer, Solid, SolidKind,
};
use super::map::BlockKey;
use super::shapes::{Ceiling, Form, House, Span, TileShapes, axis, dist, lin, sides};
use super::weather::bytes;
use crate::package::TileKey;
use crate::tunnels;

/// The neighbours in the bits of [`Columns::neighbours`]: (east, south)
/// steps.
pub const NEIGHBOURS: [(i32, i32); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (-1, 0),
    (1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];

/// A road this much under the ground shown lies in a cutting (m), and this
/// much over it on a bank.
const CUTTING_M: f32 = 0.35;
/// Room beside a road in a cutting (m).
const CUTTING_SIDE_M: f32 = 0.5;
/// Height of the way through a house a road goes through (m).
const PASSAGE_M: f32 = 4.5;
/// "Up to the sky" of a void (m).
const SKY: f32 = 1.0e5;

/// A tile with the neighbours there are.
pub struct Around<'a> {
    pub tile: &'a TileShapes,
    /// By [`NEIGHBOURS`].
    pub neighbours: [Option<&'a TileShapes>; 8],
}

impl<'a> Around<'a> {
    /// Tile `tile` with its neighbours from `get`.
    pub fn new(tile: &'a TileShapes, get: impl Fn(TileKey) -> Option<&'a TileShapes>) -> Self {
        Self {
            tile,
            neighbours: NEIGHBOURS.map(|(x, z)| {
                get(TileKey {
                    x: tile.key.x + x,
                    z: tile.key.z + z,
                })
            }),
        }
    }

    fn bits(&self) -> u8 {
        (0..8)
            .filter(|&i| self.neighbours[i].is_some())
            .fold(0, |b, i| b | 1 << i)
    }

    /// The tiles there are with their offset from this one (m).
    fn all(&self) -> impl Iterator<Item = (&'a TileShapes, [f32; 2])> + '_ {
        let size = self.tile.size;
        std::iter::once((self.tile, [0.0, 0.0])).chain(
            self.neighbours
                .iter()
                .zip(NEIGHBOURS)
                .filter_map(move |(n, (x, z))| n.map(|n| (n, [x as f32 * size, z as f32 * size]))),
        )
    }

    /// The far columns: the tile in cells of 8 m.
    pub fn far(&self) -> Columns {
        self.columns([0.0, 0.0], self.tile.size / CELLS as f32, FAR_SAMPLES, true)
    }

    /// The near columns of one of the tile's blocks (0 – 7 each way) in
    /// cells of 1 m.
    pub fn near(&self, block: [i32; 2]) -> Columns {
        let side = self.tile.size / BLOCKS_PER_TILE as f32;
        self.columns(
            [block[0] as f32 * side, block[1] as f32 * side],
            side / CELLS as f32,
            1,
            false,
        )
    }

    /// [`Around::near`] of block `key`, if it is in this tile.
    pub fn block(&self, key: BlockKey) -> Option<Columns> {
        let (tile, at) = key.tile();
        (tile == self.tile.key).then(|| self.near(at))
    }

    /// The square of [`CELLS`]² cells of `cell` metres from `from` (metres
    /// from the tile's corner), each measured at `per` × `per` points.
    fn columns(&self, from: [f32; 2], cell: f32, per: usize, far: bool) -> Columns {
        let t = self.tile;
        let corners: Vec<f32> = (0..CORNERS * CORNERS)
            .map(|i| {
                t.height(
                    from[0] + (i % CORNERS) as f32 * cell,
                    from[1] + (i / CORNERS) as f32 * cell,
                )
            })
            .collect();
        let mut out = Packer::new(cell, &corners);
        let grid = Grid {
            from,
            step: cell / per as f32,
            n: CELLS * per,
        };
        let mut p = Points::new(&grid);
        // What stands on the ground first, then what lies on it.
        for (s, off) in self.all() {
            for (i, h) in s.houses.iter().enumerate() {
                p.house(&grid, h, off, i);
            }
            for c in &s.crowns {
                p.crown(&grid, c, off);
            }
            for r in &s.strips {
                p.strip(&grid, r, off, t);
            }
            for b in &s.spans {
                p.span(&grid, b, off, t);
            }
        }
        let colours = t.far.as_ref().filter(|_| far).unwrap_or(&t.near);
        let class = t.cells as f32 / t.size;
        let share = 1.0 / (per * per) as f32;
        for k in 0..CELLS {
            for i in 0..CELLS {
                let mid = out.middle(i, k);
                let mut m = Mix::default();
                for b in 0..per {
                    for a in 0..per {
                        let at = (k * per + b) * grid.n + i * per + a;
                        let [x, z] = grid.at(i * per + a, k * per + b);
                        let lu = |v: f32| ((v * class) as usize).min(t.cells - 1);
                        let l = lu(z) * t.cells + lu(x);
                        let level = t.water.get(l).copied().unwrap_or(f32::NAN);
                        m.point(&p, at, colours[l], level, mid);
                    }
                }
                out.put(i, k, &m.cell(share, mid));
            }
        }
        let mut c = out.finish();
        c.neighbours = self.bits();
        c
    }
}

/// Points per side of a far cell (2 m apart).
const FAR_SAMPLES: usize = 4;

/// The points a square is measured at.
struct Grid {
    from: [f32; 2],
    step: f32,
    n: usize,
}

impl Grid {
    #[inline(always)]
    fn at(&self, i: usize, k: usize) -> [f32; 2] {
        [
            self.from[0] + (i as f32 + 0.5) * self.step,
            self.from[1] + (k as f32 + 0.5) * self.step,
        ]
    }

    /// Calls `f` for the points in the box `lo` – `hi`.
    #[inline(always)]
    fn each(&self, lo: [f32; 2], hi: [f32; 2], mut f: impl FnMut(usize, f32, f32)) {
        let first = |v: f32, o: f32| ((v - o) / self.step - 0.5).ceil().max(0.0) as usize;
        let end = |v: f32, o: f32| {
            (((v - o) / self.step - 0.5).floor() + 1.0).clamp(0.0, self.n as f32) as usize
        };
        for k in first(lo[1], self.from[1])..end(hi[1], self.from[1]) {
            for i in first(lo[0], self.from[0])..end(hi[0], self.from[0]) {
                let [x, z] = self.at(i, k);
                f(k * self.n + i, x, z);
            }
        }
    }
}

/// What is at each point; the lists only where something is.
struct Points {
    /// Number into `solids` + 1.
    first: Vec<u32>,
    solids: Vec<(Solid, u32)>,
    /// The road or stream: its colour, kind, height; the nearest axis wins.
    way: Vec<Way>,
    /// Lowest, highest, summed depth, colour × depth (linear).
    crowns: Vec<[f32; 6]>,
}

#[derive(Clone, Copy)]
struct Way {
    /// Distance from the axis as a share of the half width (1: none).
    share: f32,
    y: f32,
    colour: [u8; 3],
    kind: GroundKind,
}

impl Points {
    fn new(g: &Grid) -> Self {
        Self {
            first: vec![0; g.n * g.n],
            solids: Vec::new(),
            way: Vec::new(),
            crowns: Vec::new(),
        }
    }

    fn add(&mut self, at: usize, s: Solid) {
        self.solids.push((s, self.first[at]));
        self.first[at] = self.solids.len() as u32;
    }

    fn list(&self, at: usize) -> impl Iterator<Item = &Solid> {
        let mut next = self.first[at];
        std::iter::from_fn(move || {
            let (s, n) = self.solids.get((next as usize).checked_sub(1)?)?;
            next = *n;
            Some(s)
        })
    }

    fn house(&mut self, g: &Grid, h: &House, off: [f32; 2], number: usize) {
        let _ = number;
        let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        for p in &h.outline {
            for j in 0..2 {
                lo[j] = lo[j].min(p[j] + off[j]);
                hi[j] = hi[j].max(p[j] + off[j]);
            }
        }
        g.each(lo, hi, |at, x, z| {
            let q = [x - off[0], z - off[1]];
            if !within(&h.outline, q) || h.holes.iter().any(|r| within(r, q)) {
                return;
            }
            let top = h.eave + h.up(q);
            self.add(
                at,
                Solid {
                    kind: if h.lo.is_some() {
                        SolidKind::Slab
                    } else {
                        SolidKind::Block
                    },
                    lo: h.lo.unwrap_or(f32::NEG_INFINITY),
                    hi: top,
                    side: h.wall,
                    top: h.roof,
                    under: h.wall,
                    ..Solid::default()
                },
            );
        });
    }

    fn crown(&mut self, g: &Grid, c: &super::shapes::Crown, off: [f32; 2]) {
        let (cx, cz) = (c.x + off[0], c.z + off[1]);
        // At least one point of a small crown.
        let r = c.r.max(g.step * 0.71);
        let thin = (c.r / r).powi(2);
        if cx + r < g.from[0]
            || cz + r < g.from[1]
            || cx - r > g.from[0] + g.step * g.n as f32
            || cz - r > g.from[1] + g.step * g.n as f32
        {
            return;
        }
        if self.crowns.is_empty() {
            self.crowns = vec![[f32::INFINITY, f32::NEG_INFINITY, 0.0, 0.0, 0.0, 0.0]; g.n * g.n];
        }
        let rgb = lin(c.colour);
        let (mid, half) = ((c.lo + c.hi) / 2.0, (c.hi - c.lo) / 2.0);
        let crowns = &mut self.crowns;
        g.each([cx - r, cz - r], [cx + r, cz + r], |at, x, z| {
            let d2 = ((x - cx).powi(2) + (z - cz).powi(2)) / (r * r);
            if d2 >= 1.0 {
                return;
            }
            let (lo, hi) = if c.cone {
                (c.lo, c.lo + (c.hi - c.lo) * (1.0 - d2.sqrt()))
            } else {
                let e = half * (1.0 - d2).sqrt();
                (mid - e, mid + e)
            };
            let depth = (hi - lo) * c.density * thin;
            let w = &mut crowns[at];
            w[0] = w[0].min(lo);
            w[1] = w[1].max(hi);
            w[2] += depth;
            for j in 0..3 {
                w[3 + j] += depth * rgb[j];
            }
        });
    }

    fn strip(&mut self, g: &Grid, s: &super::shapes::Strip, off: [f32; 2], t: &TileShapes) {
        let a = [s.a[0] + off[0], s.a[1], s.a[2] + off[1]];
        let b = [s.b[0] + off[0], s.b[1], s.b[2] + off[1]];
        let reach = s.half + CUTTING_SIDE_M;
        let lo = [a[0].min(b[0]) - reach, a[2].min(b[2]) - reach];
        let hi = [a[0].max(b[0]) + reach, a[2].max(b[2]) + reach];
        let end = g.step * g.n as f32;
        if hi[0] < g.from[0]
            || hi[1] < g.from[1]
            || lo[0] > g.from[0] + end
            || lo[1] > g.from[1] + end
        {
            return;
        }
        if self.way.is_empty() {
            self.way = vec![
                Way {
                    share: f32::INFINITY,
                    y: 0.0,
                    colour: [0; 3],
                    kind: GroundKind::Land,
                };
                g.n * g.n
            ];
        }
        let mut cuts = Vec::new();
        let way = &mut self.way;
        g.each(lo, hi, |at, x, z| {
            let (d, along, _) = axis(a, b, x, z);
            let d = d.abs();
            if d > reach {
                return;
            }
            let y = a[1] + (b[1] - a[1]) * along;
            let share = d / s.half.max(0.1);
            if share <= 1.0 && share < way[at].share {
                way[at] = Way {
                    share,
                    y,
                    colour: s.colour,
                    kind: if s.water {
                        GroundKind::Water
                    } else {
                        GroundKind::Road
                    },
                };
            }
            // Deeper than the terrain's grid shows.
            if !s.water && t.height(x, z) - y > CUTTING_M {
                cuts.push((at, y));
            }
        });
        for (at, y) in cuts {
            self.add(
                at,
                Solid {
                    kind: SolidKind::Void,
                    lo: y,
                    hi: SKY,
                    side: s.colour,
                    top: s.colour,
                    under: s.colour,
                    floor: Some(GroundKind::Road),
                    ..Solid::default()
                },
            );
        }
    }

    fn span(&mut self, g: &Grid, s: &Span, off: [f32; 2], t: &TileShapes) {
        let a = [s.a[0] + off[0], s.a[1], s.a[2] + off[1]];
        let b = [s.b[0] + off[0], s.b[1], s.b[2] + off[1]];
        // A tube's shell is one cell thick, so it is closed.
        let shell = g.step.max(tunnels::LINING_M as f32) * 1.5;
        let tube = matches!(s.form, Form::Tube { .. });
        let reach = s.half + if tube { shell } else { 0.0 };
        // The pieces of an axis overlap a little, so a bend has no gap.
        let join = if tube || matches!(s.form, Form::Deck { .. }) {
            s.half * 0.25
        } else {
            0.0
        };
        let grow = reach + join;
        let mut add = Vec::new();
        g.each(
            [a[0].min(b[0]) - grow, a[2].min(b[2]) - grow],
            [a[0].max(b[0]) + grow, a[2].max(b[2]) + grow],
            |at, x, z| {
                let (d, along, beyond) = axis(a, b, x, z);
                if d.abs() > reach || beyond > join {
                    return;
                }
                let y = a[1] + (b[1] - a[1]) * along;
                let plain = Solid {
                    side: s.side,
                    top: s.top,
                    under: s.under,
                    ..Solid::default()
                };
                match s.form {
                    Form::Plain | Form::Deck { .. } => {
                        let mut v = Solid { hi: y, ..plain };
                        if let Some([p, q]) = s.down {
                            v.kind = SolidKind::Slab;
                            v.lo = y - (p + (q - p) * along);
                        }
                        if let Form::Deck { road, colour } = s.form
                            && d.abs() <= road
                        {
                            v.top = colour;
                            v.floor = Some(GroundKind::Road);
                        }
                        add.push((at, v));
                    }
                    Form::Tube { ceiling, walls } => {
                        let ground = t.height(x, z);
                        let high = match ceiling {
                            Ceiling::Vault => {
                                tunnels::roof_height(f64::from(d), f64::from(s.half)) as f32
                            }
                            Ceiling::Flat(h) => h,
                            Ceiling::None => SKY,
                        };
                        let lining = tunnels::LINING_M as f32;
                        if d.abs() <= s.half {
                            add.push((
                                at,
                                Solid {
                                    kind: SolidKind::Void,
                                    lo: y,
                                    hi: y + high,
                                    floor: Some(GroundKind::Road),
                                    ..plain
                                },
                            ));
                            if ceiling != Ceiling::None && ground < y + high + lining {
                                add.push((
                                    at,
                                    Solid {
                                        kind: SolidKind::Slab,
                                        lo: y + high,
                                        hi: y + high + lining,
                                        top: s.side,
                                        ..plain
                                    },
                                ));
                            }
                        } else if walls[usize::from(d > 0.0)] && ground < y + high {
                            add.push((
                                at,
                                Solid {
                                    kind: SolidKind::Block,
                                    hi: y + high + lining,
                                    top: s.side,
                                    ..plain
                                },
                            ));
                        }
                    }
                }
            },
        );
        for (at, v) in add {
            self.add(at, v);
        }
    }
}

impl House {
    /// The roof over the eaves at `q`.
    fn up(&self, q: [f32; 2]) -> f32 {
        if self.rise <= 0.0 {
            return 0.0;
        }
        let near = match self.ridge {
            // To the nearer of the two long walls.
            Some(r) => {
                let across = |p: [f32; 2]| p[0] * r[1] - p[1] * r[0];
                let (lo, hi) = self
                    .outline
                    .iter()
                    .map(|p| across(*p))
                    .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), v| {
                        (a.min(v), b.max(v))
                    });
                let v = across(q);
                (v - lo).min(hi - v).max(0.0)
            }
            None => sides(&self.outline)
                .map(|(a, b)| to_side(q, a, b))
                .fold(f32::INFINITY, f32::min),
        };
        self.rise * (near / self.inset).min(1.0)
    }
}

/// Distance of `p` from the side a – b.
fn to_side(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let l2 = (d[0] * d[0] + d[1] * d[1]).max(1e-9);
    let t = (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0);
    dist(p, [a[0] + d[0] * t, a[1] + d[1] * t])
}

/// Whether `p` is inside the ring.
fn within(ring: &[[f32; 2]], p: [f32; 2]) -> bool {
    sides(ring).fold(false, |odd, (a, b)| {
        let crosses = (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0];
        odd != crosses
    })
}

/// The points of one cell taken together.
#[derive(Default)]
struct Mix {
    ground: [f32; 3],
    kinds: [u32; 3],
    /// The solids of the cell so far with how many points have them (sums
    /// of their heights in `lo` and `hi`).
    solids: Vec<(Solid, u32)>,
    points: u32,
    crown_through: f32,
    crown_depth: f32,
    crown: [f32; 5],
}

/// Whether two points' solids are the same thing: joined to one span.
fn same(a: &Solid, b: &Solid) -> bool {
    a.kind == b.kind && a.floor.is_some() == b.floor.is_some()
}

impl Mix {
    fn point(&mut self, p: &Points, at: usize, land: [u8; 3], level: f32, mid: f32) {
        self.points += 1;
        let mut colour = land;
        let mut kind = GroundKind::Land;
        let mut list: Vec<Solid> = p.list(at).copied().collect();
        let water = Solid {
            hi: level,
            side: land,
            top: land,
            under: land,
            floor: Some(GroundKind::Water),
            ..Solid::default()
        };
        if level.is_finite() {
            kind = GroundKind::Water;
            if level > mid + 0.05 {
                list.push(water);
            }
        }
        let way = p.way.get(at).filter(|w| w.share <= 1.0);
        if let Some(w) = way {
            // A deck above has its own road; here only what lies on (or
            // near) the ground.
            let up = w.y - mid;
            let on_deck = list
                .iter()
                .any(|s| s.kind == SolidKind::Slab && (s.hi - w.y).abs() < 1.0);
            if !on_deck {
                (colour, kind) = (w.colour, w.kind);
                if up > CUTTING_M && w.kind == GroundKind::Road {
                    list.push(Solid {
                        hi: w.y,
                        side: land,
                        top: w.colour,
                        under: land,
                        floor: Some(w.kind),
                        ..Solid::default()
                    });
                }
                // Through a house.
                let house = list
                    .iter()
                    .find(|s| s.kind == SolidKind::Block && s.floor.is_none() && s.hi > w.y + 2.0)
                    .copied();
                if let Some(h) = house
                    && w.kind == GroundKind::Road
                {
                    list.push(Solid {
                        kind: SolidKind::Void,
                        lo: w.y.min(mid),
                        hi: w.y + PASSAGE_M,
                        side: h.side,
                        top: w.colour,
                        under: h.side,
                        floor: Some(GroundKind::Road),
                        ..Solid::default()
                    });
                }
            }
        }
        let l = lin(colour);
        for (sum, v) in self.ground.iter_mut().zip(l) {
            *sum += v;
        }
        self.kinds[kind as usize] += 1;
        // Of several blocks the highest counts, of several voids the
        // union.
        let mut mine: Vec<Solid> = Vec::new();
        for s in list {
            match mine
                .iter_mut()
                .find(|m| m.kind == s.kind && s.kind != SolidKind::Slab)
            {
                Some(m) if s.kind == SolidKind::Block => {
                    if s.hi > m.hi {
                        *m = s;
                    }
                }
                Some(m) => {
                    m.lo = m.lo.min(s.lo);
                    m.hi = m.hi.max(s.hi);
                }
                None => mine.push(s),
            }
        }
        for s in mine {
            // A low thing under the ground shows nothing.
            if s.kind != SolidKind::Void && s.hi <= mid {
                continue;
            }
            let near = |m: &Solid| {
                same(m, &s) && (s.kind != SolidKind::Slab || s.lo < m.hi && s.hi > m.lo)
            };
            let sums = self.solids.iter_mut().find(|(m, n)| {
                let k = 1.0 / *n as f32;
                near(&Solid {
                    lo: m.lo * k,
                    hi: m.hi * k,
                    ..*m
                })
            });
            match sums {
                Some((m, n)) => {
                    m.lo += s.lo;
                    m.hi += s.hi;
                    *n += 1;
                }
                None => self.solids.push((s, 1)),
            }
        }
        let mut through = 1.0;
        if let Some(w) = p.crowns.get(at)
            && w[2] > 0.0
        {
            through = (-w[2]).exp();
            let taken = 1.0 - through;
            self.crown_depth += taken;
            self.crown[0] += taken * w[0];
            self.crown[1] += taken * w[1];
            for j in 0..3 {
                self.crown[2 + j] += taken * w[3 + j] / w[2];
            }
        }
        self.crown_through += through;
    }

    fn cell(&mut self, share: f32, mid: f32) -> Cell {
        // What most of the cell is; half a cell of road is a road.
        let kind = (0..3).max_by_key(|&k| self.kinds[k]).unwrap_or(0);
        // A tunnel is kept from a quarter of the cell, so it stays open.
        let needs = |k: SolidKind| match k {
            SolidKind::Void => 0.25,
            _ => 0.5,
        };
        let mut solids: Vec<Solid> = self
            .solids
            .iter()
            .filter(|(s, n)| *n as f32 * share >= needs(s.kind) - 1e-3)
            .map(|(s, n)| Solid {
                lo: if s.kind == SolidKind::Block {
                    0.0
                } else {
                    s.lo / *n as f32
                },
                hi: s.hi / *n as f32,
                ..*s
            })
            .collect();
        solids.sort_by(|a, b| {
            let first = |s: &Solid| u8::from(s.kind != SolidKind::Void);
            (first(a), a.lo)
                .partial_cmp(&(first(b), b.lo))
                .expect("finite")
        });
        let crown = (self.crown_depth > 0.0).then(|| {
            let k = 1.0 / self.crown_depth;
            let (lo, hi) = (self.crown[0] * k - mid, self.crown[1] * k - mid);
            let depth = -(self.crown_through * share).max(1e-4).ln();
            // A step of the heights' at least.
            let (lo, hi) = (lo.max(0.0), hi.max(lo.max(0.0) + 0.5));
            CrownCell {
                lo,
                hi,
                density: depth / (hi - lo),
                colour: bytes([self.crown[2] * k, self.crown[3] * k, self.crown[4] * k]),
            }
        });
        Cell {
            ground: bytes(self.ground.map(|v| v * share)),
            kind: GroundKind::of(kind as u8),
            solids,
            crown,
        }
    }
}
