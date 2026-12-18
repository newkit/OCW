//! The block-local road graph (spec 4.7.5, stage E1): the road graph cut
//! at the uniform 8 km block lines before its heights are solved, the
//! border contracts the blocks' height solves meet at those lines, and
//! the global check of the edges' ids.
//!
//! - **The cut** ([`cut_at_lines`]): every edge that crosses a block line
//!   is cut there into pieces, each wholly in one block, with a **cut
//!   vertex exactly on the line** (its coordinate across the line set to
//!   the line, so a later cut at the same lines – the grid's 16 km blocks
//!   – finds nothing more to cut). A cut vertex gets a **stable key**
//!   ([`cut_key`]: the cut edge's id and the vertex's UTM position in
//!   millimetres, with [`KEY_FLAG`]) – the same in every build of the same
//!   road, whatever the build's box; a vertex of the graph that lies on a
//!   line itself gets [`vertex_key`]. Pieces get ids of their own
//!   ([`piece_id`]); the first piece keeps the edge's place in the list,
//!   the others are appended, so [`Cut::remap`] moves anything placed on
//!   the edge (snapped ends, height points) to its piece.
//! - **The border contract** ([`Contract`]): what one block's solve fixes
//!   for its neighbour at a shared vertex – the height and the grade of
//!   the road leaving the block there. The neighbour's solve holds both as
//!   equality rows (`surface_solve`, the block-local solve), relaxed to
//!   [`RELAX_M`] where they cannot hold, else both blocks are solved
//!   together. Contracts are kept per block in a text file
//!   ([`ContractBook::write_block`], [`ContractBook::read_dir`]), keyed
//!   by the vertex key and placed in absolute UTM millimetres, so a block
//!   built months later from another box finds them.
//! - **Edge ids** ([`check_ids`], W2 (a)): the 64-bit ids are checked
//!   against a global index (one sorted table per 64 km square,
//!   [`IdIndex`]); an id that another road holds is re-salted
//!   deterministically, and the re-salted id is the same in every later
//!   build.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ocw_world::geo::UtmZone;
use ocw_world::graph::{Edge, EdgeId, PROFILE_STEP_M, RoadGraph, VertexId, fnv1a};

/// The road block side (km; 4.7.5: uniform 8 × 8 km blocks).
pub const BLOCK_KM: i32 = 8;
/// The road block side (m).
pub const BLOCK_M: f64 = BLOCK_KM as f64 * 1000.0;
/// How far a border contract may give way before both blocks are solved
/// together (m, 4.7.5 *The border contract*).
pub const RELAX_M: f64 = 0.05;
/// The flag bit of a border vertex key (W2: a cut vertex's key never
/// equals an OSM node id).
pub const KEY_FLAG: u64 = ocw_world::grid::keyed::KEY_FLAG;
/// The side of the squares of the id index (m; 4.7.4's 64 km squares).
pub const SQUARE_M: f64 = 64_000.0;

/// A block: (row, column) of the solve's layout – row = ⌊−N / side⌋,
/// column = ⌊E / side⌋, so rows run north to south.
pub type BlockKey = (i64, i64);

/// Where the block lines lie in a graph's local metres: the frame's false
/// origin (x = E − `e0`, z = `n0` − N) and the block side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lines {
    pub zone: Option<UtmZone>,
    pub e0: f64,
    pub n0: f64,
    pub block_m: f64,
}

impl Lines {
    /// The 8 km lines of a UTM frame.
    pub fn of_frame(f: &ocw_world::geo::UtmFrame) -> Self {
        Self {
            zone: Some(f.zone),
            e0: f.easting0,
            n0: f.northing0,
            block_m: BLOCK_M,
        }
    }

    /// The solve's block anchor (`surface_solve::grid_anchor`).
    pub fn anchor(&self) -> [f64; 2] {
        [-self.e0, self.n0]
    }

    /// Absolute (E, N) of a local point.
    pub fn abs(&self, p: [f64; 2]) -> [f64; 2] {
        [self.e0 + p[0], self.n0 - p[1]]
    }

    /// The block of a local point.
    pub fn block_of(&self, p: [f64; 2]) -> BlockKey {
        let [e, n] = self.abs(p);
        (
            (-n / self.block_m).floor() as i64,
            (e / self.block_m).floor() as i64,
        )
    }

    /// "32N/456/5400/8": the zone, the south-west corner (km) and the side.
    pub fn name(&self, b: BlockKey) -> String {
        let km = (self.block_m / 1000.0).round() as i64;
        let zone = self.zone.map_or("local".to_string(), |z| z.label());
        format!("{zone}/{}/{}/{km}", b.1 * km, -(b.0 + 1) * km)
    }

    /// The inverse of [`Self::name`] (the zone and side must match).
    pub fn parse(&self, s: &str) -> Option<BlockKey> {
        let km = (self.block_m / 1000.0).round() as i64;
        let mut it = s.trim().split('/');
        let zone = it.next()?;
        let want = self.zone.map_or("local".to_string(), |z| z.label());
        if zone != want {
            return None;
        }
        let e: i64 = it.next()?.parse().ok()?;
        let n: i64 = it.next()?.parse().ok()?;
        let side: i64 = it.next()?.parse().ok()?;
        (side == km && e % km == 0 && n % km == 0 && it.next().is_none())
            .then_some((-(n / km) - 1, e / km))
    }

    /// The square of the id index of a local point: (zone, E km, N km of its
    /// south-west corner).
    fn square_of(&self, p: [f64; 2]) -> (String, i64, i64) {
        let [e, n] = self.abs(p);
        let s = SQUARE_M;
        (
            self.zone.map_or("local".to_string(), |z| z.label()),
            ((e / s).floor() * s / 1000.0) as i64,
            ((n / s).floor() * s / 1000.0) as i64,
        )
    }
}

fn mm(x: f64) -> i64 {
    (x * 1000.0).round() as i64
}

/// The key of the cut vertex of edge `id` at local point `p` (W2: the
/// edge's id and the absolute position, with [`KEY_FLAG`]).
/// The same key as the `OCWBLK03` blocks' ([`ocw_world::grid::keyed::cut_key`]).
pub fn cut_key(lines: &Lines, id: EdgeId, p: [f64; 2]) -> u64 {
    let [e, n] = lines.abs(p);
    ocw_world::grid::keyed::cut_key(id, e, n)
}

/// The key of a graph vertex that lies on a block line (by its position;
/// the `OCWBLK03` blocks' key of the vertex,
/// [`ocw_world::grid::keyed::vertex_key`]).
pub fn vertex_key(lines: &Lines, p: [f64; 2]) -> u64 {
    let [e, n] = lines.abs(p);
    ocw_world::grid::keyed::vertex_key(e, n)
}

/// The id of piece `k` of edge `id` cut at the 8 km lines.
pub fn piece_id(id: EdgeId, k: u16) -> EdgeId {
    let mut b = Vec::with_capacity(14);
    b.extend(id.0.to_le_bytes());
    b.extend(b"blk8");
    b.extend(k.to_le_bytes());
    EdgeId(fnv1a(&b))
}

/// What [`cut_at_lines`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cut {
    /// The cut vertices and their keys.
    pub keys: BTreeMap<u32, u64>,
    /// Per cut edge (its index before the cut): its pieces' indices and
    /// where each starts along it (m).
    pub pieces: BTreeMap<usize, Vec<(usize, f64)>>,
}

impl Cut {
    /// A place on edge `e` (`arc` m from its start, before the cut) on its
    /// piece.
    pub fn remap(&self, e: usize, arc: f64) -> (usize, f64) {
        match self.pieces.get(&e) {
            None => (e, arc),
            Some(ps) => {
                let k = ps.iter().rposition(|&(_, s)| s <= arc).unwrap_or(0);
                (ps[k].0, (arc - ps[k].1).max(0.0))
            }
        }
    }

    /// The edges cut.
    pub fn edges_cut(&self) -> usize {
        self.pieces.len()
    }
}

fn lerp(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The crossings of segment a → b with the lines, as (t, point on the
/// line), t in (0, 1), sorted; the coordinate across the line is the
/// line's own.
fn crossings(lines: &Lines, a: [f64; 2], b: [f64; 2]) -> Vec<(f64, [f64; 2])> {
    let mut out: Vec<(f64, usize, [f64; 2])> = Vec::new();
    let bm = lines.block_m;
    // Easting lines (x = k·bm − e0) and northing lines (z = n0 − k·bm).
    for axis in 0..2 {
        let (u0, u1) = if axis == 0 {
            (lines.e0 + a[0], lines.e0 + b[0])
        } else {
            (lines.n0 - a[1], lines.n0 - b[1])
        };
        let (lo, hi) = (u0.min(u1), u0.max(u1));
        let mut k = (lo / bm).floor() + 1.0;
        while k * bm < hi {
            let t = (k * bm - u0) / (u1 - u0);
            if t > 0.0 && t < 1.0 {
                let mut p = lerp(a, b, t);
                p[axis] = if axis == 0 {
                    k * bm - lines.e0
                } else {
                    lines.n0 - k * bm
                };
                out.push((t, axis, p));
            }
            k += 1.0;
        }
    }
    out.sort_by(|x, y| x.0.total_cmp(&y.0));
    // A crossing at a corner: one point on both lines.
    let mut merged: Vec<(f64, [f64; 2])> = Vec::new();
    for (t, axis, p) in out {
        match merged.last_mut() {
            Some(last) if (t - last.0).abs() < 1e-12 => last.1[axis] = p[axis],
            _ => merged.push((t, p)),
        }
    }
    merged
}

/// One piece of an edge.
struct Piece {
    block: BlockKey,
    points: Vec<[f64; 2]>,
    start_m: f64,
}

/// `e` cut at the lines into pieces, each in one block (by the middle of
/// each stretch between crossings).
fn pieces(lines: &Lines, e: &Edge) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let mut along = 0.0;
    for w in e.points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let mut stops: Vec<(f64, [f64; 2])> = vec![(0.0, a)];
        stops.extend(crossings(lines, a, b));
        stops.push((1.0, b));
        for s in stops.windows(2) {
            let ((t0, p), (t1, q)) = (s[0], s[1]);
            if dist(p, q) <= 0.0 && t1 > t0 && !out.is_empty() {
                continue;
            }
            let block = lines.block_of(lerp(a, b, (t0 + t1) / 2.0));
            match out.last_mut() {
                Some(piece) if piece.block == block => piece.points.push(q),
                _ => out.push(Piece {
                    block,
                    points: vec![p, q],
                    start_m: along + dist(a, p),
                }),
            }
        }
        along += dist(a, b);
    }
    if out.is_empty() {
        out.push(Piece {
            block: lines.block_of(e.points[0]),
            points: e.points.clone(),
            start_m: 0.0,
        });
    }
    out
}

/// The edge's profile from `start` for `len` metres, every
/// [`PROFILE_STEP_M`] with the last sample at the end.
fn piece_profile(e: &Edge, start: f64, len: f64) -> Vec<f64> {
    if e.profile.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut s = 0.0;
    while s < len - 1e-9 {
        out.push(e.height_at(start + s).unwrap_or(0.0));
        s += PROFILE_STEP_M;
    }
    out.push(e.height_at(start + len).unwrap_or(0.0));
    out
}

/// Cuts every edge of `g` that crosses a block line (spec 4.7.5 E1). New
/// vertices and pieces are appended; nothing else moves.
pub fn cut_at_lines(g: &mut RoadGraph, lines: &Lines) -> Cut {
    let mut cut = Cut::default();
    let n = g.edges.len();
    for e in 0..n {
        let edge = &g.edges[e];
        if edge.points.len() < 2 {
            continue;
        }
        let ps = pieces(lines, edge);
        if ps.len() < 2 {
            continue;
        }
        let whole = edge.clone();
        let mut list = Vec::with_capacity(ps.len());
        let mut from = whole.from;
        for (k, p) in ps.iter().enumerate() {
            let last = k + 1 == ps.len();
            let end = *p.points.last().expect("points");
            let to = if last {
                whole.to
            } else {
                let v = VertexId(g.vertices.len() as u32);
                g.vertices.push(end);
                cut.keys.insert(v.0, cut_key(lines, whole.id, end));
                v
            };
            let len: f64 = p.points.windows(2).map(|w| dist(w[0], w[1])).sum();
            let piece = Edge {
                id: piece_id(whole.id, k as u16),
                from,
                to,
                points: p.points.clone(),
                profile: piece_profile(&whole, p.start_m, len),
                dead_end_m: whole.dead_end_m.map(|d| (d - p.start_m).max(0.0)),
                boundary: whole.boundary
                    && (g.boundary_vertices.contains(&from) || g.boundary_vertices.contains(&to)),
                ..whole.clone()
            };
            let index = if k == 0 {
                g.edges[e] = piece;
                e
            } else {
                g.edges.push(piece);
                g.edges.len() - 1
            };
            list.push((index, p.start_m));
            from = to;
        }
        cut.pieces.insert(e, list);
    }
    cut
}

// --- border contracts -----------------------------------------------------------

/// A border contract (4.7.5 *The border contract*): the height of a
/// shared vertex and the grade of the road leaving the block that set it
/// (rise per metre towards the vertex, so the neighbour continues with
/// `height + grade · s`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contract {
    pub key: u64,
    /// Absolute UTM (E, N), m (kept to the millimetre).
    pub at: [f64; 2],
    pub height: f64,
    pub grade: Option<f64>,
    /// The block that set it.
    pub set_by: BlockKey,
}

/// Contracts by vertex key.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContractBook {
    pub by_key: BTreeMap<u64, Contract>,
}

const BOOK_HEADER: &str = "ocw-border-contracts 1";

impl ContractBook {
    /// The contracts set by `block`, in key order.
    pub fn of_block(&self, block: BlockKey) -> Vec<Contract> {
        self.by_key
            .values()
            .filter(|c| c.set_by == block)
            .copied()
            .collect()
    }

    /// The blocks that set contracts here.
    pub fn blocks(&self) -> BTreeSet<BlockKey> {
        self.by_key.values().map(|c| c.set_by).collect()
    }

    /// A block's file: `DIR/<zone>/<e>_<n>_<side>.contracts`.
    pub fn block_file(dir: &Path, lines: &Lines, block: BlockKey) -> std::path::PathBuf {
        let name = lines.name(block);
        let mut parts = name.split('/');
        let zone = parts.next().unwrap_or("local");
        let rest: Vec<&str> = parts.collect();
        dir.join(zone).join(format!("{}.contracts", rest.join("_")))
    }

    /// The text of one block's contracts (deterministic: sorted by key,
    /// millimetres and micro-grades).
    pub fn block_text(&self, lines: &Lines, block: BlockKey) -> String {
        let mut s = format!("{BOOK_HEADER}\nblock {}\n", lines.name(block));
        for c in self.of_block(block) {
            let grade = c
                .grade
                .map_or("-".to_string(), |g| format!("{}", (g * 1e6).round() as i64));
            s.push_str(&format!(
                "c {:016x} {} {} {} {grade}\n",
                c.key,
                mm(c.at[0]),
                mm(c.at[1]),
                mm(c.height)
            ));
        }
        s
    }

    /// Writes every block's file that set a contract here.
    pub fn write_blocks(&self, dir: &Path, lines: &Lines) -> std::io::Result<usize> {
        let mut n = 0;
        for b in self.blocks() {
            let f = Self::block_file(dir, lines, b);
            if let Some(p) = f.parent() {
                std::fs::create_dir_all(p)?;
            }
            let tmp = f.with_extension("contracts.tmp");
            std::fs::write(&tmp, self.block_text(lines, b))?;
            std::fs::rename(&tmp, &f)?;
            n += 1;
        }
        Ok(n)
    }

    /// Writes the files of `blocks` only (one whose block sets no contract
    /// here is removed; one whose text is the same is left as it is);
    /// returns how many files changed.
    pub fn write_only(
        &self,
        dir: &Path,
        lines: &Lines,
        blocks: &BTreeSet<BlockKey>,
    ) -> std::io::Result<usize> {
        let setters = self.blocks();
        let mut n = 0;
        for &b in blocks {
            let f = Self::block_file(dir, lines, b);
            if !setters.contains(&b) {
                if f.exists() {
                    std::fs::remove_file(&f)?;
                    n += 1;
                }
                continue;
            }
            let text = self.block_text(lines, b);
            if std::fs::read_to_string(&f).ok().as_deref() == Some(text.as_str()) {
                continue;
            }
            if let Some(p) = f.parent() {
                std::fs::create_dir_all(p)?;
            }
            let tmp = f.with_extension("contracts.tmp");
            std::fs::write(&tmp, text)?;
            std::fs::rename(&tmp, &f)?;
            n += 1;
        }
        Ok(n)
    }

    /// Parses one block's text into `self`.
    pub fn parse_block(&mut self, lines: &Lines, text: &str) -> Result<(), String> {
        let mut it = text.lines();
        if it.next().map(str::trim) != Some(BOOK_HEADER) {
            return Err("not a border contract file".into());
        }
        let block = it
            .next()
            .and_then(|l| l.strip_prefix("block "))
            .and_then(|n| lines.parse(n))
            .ok_or("no block line (or another zone / block size)")?;
        for l in it {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.is_empty() {
                continue;
            }
            if f.len() != 6 || f[0] != "c" {
                return Err(format!("bad line {l:?}"));
            }
            let num = |s: &str| s.parse::<i64>().map_err(|e| format!("{l:?}: {e}"));
            let key = u64::from_str_radix(f[1], 16).map_err(|e| format!("{l:?}: {e}"))?;
            let grade = if f[5] == "-" {
                None
            } else {
                Some(num(f[5])? as f64 / 1e6)
            };
            self.by_key.insert(
                key,
                Contract {
                    key,
                    at: [num(f[2])? as f64 / 1000.0, num(f[3])? as f64 / 1000.0],
                    height: num(f[4])? as f64 / 1000.0,
                    grade,
                    set_by: block,
                },
            );
        }
        Ok(())
    }

    /// Every block file under `dir` of the same zone and block size (none:
    /// an empty book).
    pub fn read_dir(dir: &Path, lines: &Lines) -> Result<Self, String> {
        let mut book = Self::default();
        let zone = lines.zone.map_or("local".to_string(), |z| z.label());
        let d = dir.join(zone);
        let Ok(rd) = std::fs::read_dir(&d) else {
            return Ok(book);
        };
        let mut files: Vec<_> = rd
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "contracts"))
            .collect();
        files.sort();
        for f in files {
            let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
            book.parse_block(lines, &text)
                .map_err(|e| format!("{}: {e}", f.display()))?;
        }
        Ok(book)
    }
}

/// How the blocks of a run are solved (spec 4.7.5 E1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// The default: a region none of whose blocks was built before (no
    /// block state or contract on disk) is solved **whole** as without
    /// blocks, and its border contracts and block states are written from
    /// that solution; a region built before is a **rebuild**: only its
    /// dirty blocks ([`LocalReport::dirty`]) are solved, block-locally
    /// against the contracts on disk, and every other block keeps its
    /// stored heights.
    #[default]
    Auto,
    /// Every block (or `only`) solved on its own (E1 part 1's mode: the
    /// measurements, a block rebuilt by hand).
    Local,
}

/// What the block-local solve takes besides the graph (spec 4.7.5 E1).
#[derive(Debug, Clone, PartialEq)]
pub struct LocalInput {
    pub lines: Lines,
    /// The cut vertices' keys ([`Cut::keys`]); other shared vertices are
    /// keyed by [`vertex_key`].
    pub keys: BTreeMap<u32, u64>,
    /// Contracts of blocks built before (published), read from disk.
    pub book: ContractBook,
    /// Solve only these blocks (the others are left as they are and
    /// count as built elsewhere); `None`: every block ([`Mode::Local`]).
    pub only: Option<BTreeSet<BlockKey>>,
    pub mode: Mode,
    /// Each edge's [`edge_signature`] (by index of the cut graph; empty:
    /// no dirty rule – every block is solved).
    pub sigs: Vec<u64>,
    /// The block states of the build before ([`StateBook::read_dir`]).
    pub states: StateBook,
}

impl LocalInput {
    pub fn new(lines: Lines, cut: &Cut) -> Self {
        Self {
            lines,
            keys: cut.keys.clone(),
            book: ContractBook::default(),
            only: None,
            mode: Mode::Local,
            sigs: Vec::new(),
            states: StateBook::default(),
        }
    }
}

/// What a block's height solve takes from outside the solve for edge `e`
/// (spec 4.7.5 E1 *Dirty blocks*): its id, its points (UTM mm), class,
/// width, bridge / tunnel / one-way and its reference profile (mm) – the
/// same road from the same sources has the same signature in every build.
pub fn edge_signature(lines: &Lines, e: &Edge) -> u64 {
    let mut b = Vec::with_capacity(64 + 16 * e.points.len() + 8 * e.profile.len());
    b.extend(b"sig1");
    b.extend(e.id.0.to_le_bytes());
    for &p in &e.points {
        let [x, y] = lines.abs(p);
        b.extend(mm(x).to_le_bytes());
        b.extend(mm(y).to_le_bytes());
    }
    b.extend(format!("{:?}{:?}", e.class, e.oneway).as_bytes());
    b.extend(mm(e.width_m).to_le_bytes());
    b.push(u8::from(e.bridge) | (u8::from(e.tunnel) << 1));
    for &h in &e.profile {
        b.extend(mm(h).to_le_bytes());
    }
    fnv1a(&b)
}

/// One block's roads as built (spec 4.7.5 E1 *Dirty blocks*): per edge
/// (by id) its [`edge_signature`] and its solved profile (mm). A rebuild
/// compares the signatures to find the dirty blocks and gives every other
/// block its stored heights back.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlockState {
    pub edges: BTreeMap<u64, (u64, Vec<i64>)>,
}

/// The block states of a build, per block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StateBook {
    pub blocks: BTreeMap<BlockKey, BlockState>,
}

impl StateBook {
    /// `DIR/32N/456_5400_8.roads`.
    pub fn block_file(dir: &Path, lines: &Lines, block: BlockKey) -> std::path::PathBuf {
        let name = lines.name(block);
        let mut it = name.split('/');
        let zone = it.next().unwrap_or("local").to_string();
        let rest: Vec<&str> = it.collect();
        dir.join(zone).join(format!("{}.roads", rest.join("_")))
    }

    /// A block's file: `# OCW block roads 1 BLOCK`, then one line per edge
    /// by growing id: `e ID SIGNATURE H0 H1 …` (hex, hex, heights in mm).
    pub fn block_text(&self, lines: &Lines, block: BlockKey) -> String {
        let mut t = format!("# OCW block roads 1 {}\n", lines.name(block));
        if let Some(b) = self.blocks.get(&block) {
            for (id, (sig, heights)) in &b.edges {
                t.push_str(&format!("e {id:016x} {sig:016x}"));
                for h in heights {
                    t.push_str(&format!(" {h}"));
                }
                t.push('\n');
            }
        }
        t
    }

    /// Writes the files of `blocks` (a block without roads: its file
    /// removed); returns how many files changed.
    pub fn write_blocks(
        &self,
        dir: &Path,
        lines: &Lines,
        blocks: &BTreeSet<BlockKey>,
    ) -> std::io::Result<usize> {
        let mut changed = 0;
        for &b in blocks {
            let path = Self::block_file(dir, lines, b);
            if !self.blocks.contains_key(&b) {
                if path.exists() {
                    std::fs::remove_file(&path)?;
                    changed += 1;
                }
                continue;
            }
            let text = self.block_text(lines, b);
            if std::fs::read_to_string(&path).ok().as_deref() == Some(text.as_str()) {
                continue;
            }
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(&path, text)?;
            changed += 1;
        }
        Ok(changed)
    }

    /// Reads one block's file into the book.
    pub fn parse_block(&mut self, lines: &Lines, text: &str) -> Result<(), String> {
        let mut it = text.lines();
        let head = it.next().unwrap_or_default();
        let name = head
            .strip_prefix("# OCW block roads 1 ")
            .ok_or("not a block roads file (version 1)")?;
        let block = lines
            .parse(name)
            .ok_or_else(|| format!("{name}: not an 8 km block of this zone"))?;
        let mut state = BlockState::default();
        for (n, line) in it.enumerate() {
            let mut w = line.split_whitespace();
            if w.next() != Some("e") {
                return Err(format!("line {}: not an edge", n + 2));
            }
            let hex = |x: Option<&str>| -> Result<u64, String> {
                u64::from_str_radix(x.ok_or("short line")?, 16).map_err(|e| e.to_string())
            };
            let id = hex(w.next())?;
            let sig = hex(w.next())?;
            let heights = w
                .map(|x| x.parse::<i64>().map_err(|e| e.to_string()))
                .collect::<Result<Vec<_>, _>>()?;
            state.edges.insert(id, (sig, heights));
        }
        self.blocks.insert(block, state);
        Ok(())
    }

    /// The block states in `dir` (the zone's folder; none: an empty book).
    pub fn read_dir(dir: &Path, lines: &Lines) -> Result<Self, String> {
        let mut book = Self::default();
        let zone = lines.zone.map_or("local".to_string(), |z| z.label());
        let Ok(rd) = std::fs::read_dir(dir.join(&zone)) else {
            return Ok(book);
        };
        let mut paths: Vec<_> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "roads"))
            .collect();
        paths.sort();
        for p in paths {
            let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            book.parse_block(lines, &text)
                .map_err(|e| format!("{}: {e}", p.display()))?;
        }
        Ok(book)
    }

    /// The states of the run's `blocks` from the solved graph `g`
    /// (`edge_blocks`: each edge's block, `sigs` its signature).
    pub fn of_graph(
        g: &RoadGraph,
        edge_blocks: &[BlockKey],
        sigs: &[u64],
        blocks: &BTreeSet<BlockKey>,
    ) -> Self {
        let mut book = Self::default();
        for (e, edge) in g.edges.iter().enumerate() {
            let (Some(&b), Some(&sig)) = (edge_blocks.get(e), sigs.get(e)) else {
                continue;
            };
            if !blocks.contains(&b) {
                continue;
            }
            book.blocks.entry(b).or_default().edges.insert(
                edge.id.0,
                (sig, edge.profile.iter().map(|&h| mm(h)).collect()),
            );
        }
        book
    }
}

/// What the block-local solve did (spec 4.7.5 E1; in `surface_solve`'s
/// report).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LocalReport {
    pub blocks: usize,
    /// Vertices shared by two or more blocks.
    pub border_vertices: usize,
    /// Contracts held as equality rows: from blocks of this run, from disk.
    pub pinned_run: usize,
    pub pinned_disk: usize,
    /// Contracts that could not hold exactly and were relaxed (≤
    /// [`RELAX_M`]): key and the block that followed.
    pub relaxed: Vec<(u64, BlockKey)>,
    /// Pairs of blocks solved together because a contract failed even
    /// relaxed.
    pub joint: Vec<(BlockKey, BlockKey)>,
    /// Contracts from disk that failed even relaxed: their neighbour has
    /// to be rebuilt with this block (not in this run).
    pub failed_disk: Vec<(u64, BlockKey)>,
    /// The largest difference of a follower's own solution from its
    /// contracts before the shared height is written (m), and of its
    /// first grade (m over the first step).
    pub height_residual_max_m: f64,
    pub grade_residual_max_m: f64,
    /// Junction surfaces spread over two blocks (left out of both solves:
    /// their roads meet at the contracts).
    pub straddling_surfaces: usize,
    /// Disk contracts whose road is gone (the neighbour needs a rebuild),
    /// and roads crossing to a block built elsewhere without a contract
    /// (new roads: the neighbour needs a rebuild).
    pub orphan_contracts: Vec<u64>,
    pub new_crossings: Vec<u64>,
    /// The contracts this run set (to be written with its blocks).
    pub book: ContractBook,
    /// The edges this run solved (indices of the cut graph).
    pub solved_edges: Vec<usize>,
    /// [`Mode::Auto`]: "fresh" (solved whole, contracts and states written
    /// for every block) or "rebuild" (the dirty blocks solved); "local":
    /// [`Mode::Local`].
    pub mode: &'static str,
    /// A rebuild's dirty blocks and why: "changed" (its roads differ from
    /// its state), "new" (no state), "surface" (a junction surface shared
    /// with a dirty block), "contract" (a road crossing its border with a
    /// dirty block is new or gone).
    pub dirty: Vec<(BlockKey, &'static str)>,
    /// Blocks of the state book whose roads are all gone.
    pub gone: Vec<BlockKey>,
    /// Edges that got their stored heights back (clean blocks).
    pub restored_edges: usize,
    /// Each edge's block (the solve's assignment) and the blocks whose
    /// contracts and states this run writes.
    pub edge_blocks: Vec<BlockKey>,
    pub written: BTreeSet<BlockKey>,
}

impl LocalReport {
    pub fn summary(&self) -> String {
        format!(
            "block-local solve: {} blocks of 8 km, {} border vertices; contracts held {} from this run, {} from disk; {} relaxed (≤ {RELAX_M} m), {} pairs solved jointly, {} disk contracts failed; residuals before the shared height: height {:.3} m, first step {:.3} m; {} junction surfaces across a block line; {} contracts without their road, {} new crossings; {} contracts set",
            self.blocks,
            self.border_vertices,
            self.pinned_run,
            self.pinned_disk,
            self.relaxed.len(),
            self.joint.len(),
            self.failed_disk.len(),
            self.height_residual_max_m,
            self.grade_residual_max_m,
            self.straddling_surfaces,
            self.orphan_contracts.len(),
            self.new_crossings.len(),
            self.book.by_key.len(),
        )
    }
}

// --- edge ids ----------------------------------------------------------------------

/// What makes an edge itself for the id check: its OSM way and its ends
/// in absolute millimetres.
pub fn identity(lines: &Lines, e: &Edge) -> u64 {
    let (a, b) = (
        lines.abs(e.points[0]),
        lines.abs(*e.points.last().expect("points")),
    );
    let mut x = Vec::with_capacity(40);
    x.extend(b"ident");
    x.extend(e.osm_way.to_le_bytes());
    for v in [a[0], a[1], b[0], b[1]] {
        x.extend(mm(v).to_le_bytes());
    }
    fnv1a(&x)
}

/// The global id index (W2 (a)): per 64 km square a sorted table of id →
/// identity.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IdIndex {
    pub squares: BTreeMap<(String, i64, i64), BTreeMap<u64, u64>>,
}

/// What [`check_ids`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IdReport {
    pub checked: usize,
    /// Old id, new id, the edge's index.
    pub resalted: Vec<(u64, u64, usize)>,
    /// Squares whose tables changed.
    pub squares_changed: usize,
}

/// The re-salted id `n` of `id`.
pub fn resalt(id: u64, n: u32) -> u64 {
    let mut b = Vec::with_capacity(16);
    b.extend(id.to_le_bytes());
    b.extend(b"salt");
    b.extend(n.to_le_bytes());
    fnv1a(&b)
}

impl IdIndex {
    fn all(&self) -> BTreeMap<u64, u64> {
        let mut m = BTreeMap::new();
        for t in self.squares.values() {
            for (&k, &v) in t {
                m.entry(k).or_insert(v);
            }
        }
        m
    }

    fn file(dir: &Path, sq: &(String, i64, i64)) -> std::path::PathBuf {
        dir.join(&sq.0).join(format!("{}_{}.ids", sq.1, sq.2))
    }

    /// Every table under `dir` (none: empty).
    pub fn read_dir(dir: &Path) -> Result<Self, String> {
        let mut ix = Self::default();
        let Ok(zones) = std::fs::read_dir(dir) else {
            return Ok(ix);
        };
        let mut zones: Vec<_> = zones.filter_map(Result::ok).map(|e| e.path()).collect();
        zones.sort();
        for z in zones.into_iter().filter(|p| p.is_dir()) {
            let zone = z
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let mut files: Vec<_> = std::fs::read_dir(&z)
                .map_err(|e| e.to_string())?
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "ids"))
                .collect();
            files.sort();
            for f in files {
                let stem = f.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let Some((e, n)) = stem.split_once('_') else {
                    continue;
                };
                let (Ok(e), Ok(n)) = (e.parse(), n.parse()) else {
                    continue;
                };
                let text =
                    std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
                let t = ix.squares.entry((zone.clone(), e, n)).or_default();
                for l in text.lines() {
                    let mut it = l.split_whitespace();
                    let (Some(a), Some(b)) = (it.next(), it.next()) else {
                        continue;
                    };
                    let (Ok(a), Ok(b)) = (u64::from_str_radix(a, 16), u64::from_str_radix(b, 16))
                    else {
                        return Err(format!("{}: bad line {l:?}", f.display()));
                    };
                    t.insert(a, b);
                }
            }
        }
        Ok(ix)
    }

    /// Writes the tables of `squares` (sorted, one `ID IDENTITY` per line).
    pub fn write_squares(
        &self,
        dir: &Path,
        squares: &BTreeSet<(String, i64, i64)>,
    ) -> std::io::Result<()> {
        for sq in squares {
            let Some(t) = self.squares.get(sq) else {
                continue;
            };
            let f = Self::file(dir, sq);
            if let Some(p) = f.parent() {
                std::fs::create_dir_all(p)?;
            }
            let mut s = String::with_capacity(t.len() * 34);
            for (k, v) in t {
                s.push_str(&format!("{k:016x} {v:016x}\n"));
            }
            let tmp = f.with_extension("ids.tmp");
            std::fs::write(&tmp, s)?;
            std::fs::rename(&tmp, &f)?;
        }
        Ok(())
    }
}

/// Checks every edge id of `g` against `index` and itself (W2 (a)): an id
/// held by another road (another identity) is re-salted ([`resalt`],
/// n = 1, 2, … until free or held by this same road), in a fixed order
/// (by id, then identity), so the result does not depend on the edges'
/// order and a road keeps its re-salted id in every later build. The
/// graph's ids then go into `index`; returns the squares that changed.
pub fn check_ids(
    g: &mut RoadGraph,
    lines: &Lines,
    index: &mut IdIndex,
) -> (IdReport, BTreeSet<(String, i64, i64)>) {
    let mut taken = index.all();
    let mut order: Vec<(u64, u64, usize)> = g
        .edges
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.points.is_empty())
        .map(|(i, e)| (e.id.0, identity(lines, e), i))
        .collect();
    order.sort_unstable();
    let mut report = IdReport {
        checked: order.len(),
        ..Default::default()
    };
    for &(id, ident, i) in &order {
        let mut new = id;
        let mut n = 0u32;
        loop {
            match taken.get(&new) {
                None => {
                    taken.insert(new, ident);
                    break;
                }
                Some(&h) if h == ident => break,
                Some(_) => {
                    n += 1;
                    new = resalt(id, n);
                }
            }
        }
        if new != id {
            g.edges[i].id = EdgeId(new);
            report.resalted.push((id, new, i));
        }
    }
    let mut changed = BTreeSet::new();
    for e in &g.edges {
        if e.points.is_empty() {
            continue;
        }
        let sq = lines.square_of(e.points[0]);
        let t = index.squares.entry(sq.clone()).or_default();
        let ident = identity(lines, e);
        if t.get(&e.id.0) != Some(&ident) {
            t.insert(e.id.0, ident);
            changed.insert(sq);
        }
    }
    report.squares_changed = changed.len();
    (report, changed)
}

#[cfg(test)]
mod tests;
