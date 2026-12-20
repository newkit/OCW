//! The name index of a streamed grid (spec 4.7.5 E4, 3.2.1 Q1): the
//! place and road names of each 64 km square, small files beside the
//! graph blocks that the globe reads for its labels and for naming a
//! picked start point, without fetching any graph block.
//!
//! - **Two levels per square** ([`NameLevel`]): `Places` – the places
//!   (cities, towns, villages, hamlets, suburbs; their kind, rank and
//!   population) and the major roads (trunk, primary, secondary), read
//!   when the globe comes down to a region; `Streets` – every other named
//!   road, read only close up. Each road is a run of edges of one name and
//!   class chained end to end and simplified to a few points
//!   ([`SIMPLIFY_M`]).
//! - **Independent of the block format:** made from the graph and places
//!   of a zone (however its blocks are stored) by [`build`], and listed in
//!   the root's `names` ([`super::root::NamesRef`]) by its SHA-256, one
//!   file per square and level (`names/32N/448_5376_64.0.ocwnames`). The
//!   square manifests stay byte for byte as they are.
//!
//! ```text
//! magic "OCWNAME1"
//! square: u16 length + UTF-8 ("32N/448/5376/64")
//! level u8 (0 places and major roads, 1 streets)
//! strings: varint count, per string varint length + UTF-8
//! places: varint count, per place:
//!   kind u8 (PlaceKind code), rank u8, population varint (0: not tagged,
//!   else population + 1), lat, lon: zigzag varint microdegrees as the
//!   difference to the place before (the first to 0), name varint (string)
//! roads: varint count, per road:
//!   class u8 (RoadClass code), name varint (string), point count varint,
//!   points: lat, lon zigzag varint microdegrees, each the difference to
//!   the point before (across roads; the first to 0)
//! ```
//!
//! Pure and wasm-safe: the bytes come from the caller.

use std::collections::{BTreeMap, HashMap};

use super::root::Square;
use crate::geo::UtmFrame;
use crate::graph::{RoadClass, RoadGraph};
use crate::places::{PlaceKind, Places};

/// The file's magic.
pub const NAMES_MAGIC: &[u8; 8] = b"OCWNAME1";
/// The folder of the name files in a version's folder.
pub const NAMES_DIR: &str = "names";
/// Largest name file accepted.
pub const MAX_NAMES_BYTES: usize = 16 << 20;
/// Roads are simplified to within this many metres of their centreline.
pub const SIMPLIFY_M: f64 = 8.0;
/// Coordinates are stored in microdegrees (about 0.1 m).
const MICRO: f64 = 1e6;

/// What a file of a square holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NameLevel {
    /// Places and the major roads (trunk, primary, secondary).
    Places = 0,
    /// The other named roads.
    Streets = 1,
}

impl NameLevel {
    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(c: u8) -> Option<Self> {
        match c {
            0 => Some(Self::Places),
            1 => Some(Self::Streets),
            _ => None,
        }
    }

    /// The level a road class's names are in.
    pub fn of_class(c: RoadClass) -> Self {
        if c <= RoadClass::Secondary {
            Self::Places
        } else {
            Self::Streets
        }
    }
}

/// The road classes by their code in the file (only add).
const CLASSES: [RoadClass; 10] = [
    RoadClass::Trunk,
    RoadClass::Primary,
    RoadClass::Secondary,
    RoadClass::Tertiary,
    RoadClass::Unclassified,
    RoadClass::Residential,
    RoadClass::Service,
    RoadClass::Track,
    RoadClass::Cycleway,
    RoadClass::Path,
];

fn class_code(c: RoadClass) -> u8 {
    CLASSES.iter().position(|&x| x == c).unwrap_or(0) as u8
}

/// The kinds of places listed (neighbourhoods, localities and isolated
/// dwellings are left out: too many and too small for the globe).
pub fn listed_kind(k: PlaceKind) -> bool {
    matches!(
        k,
        PlaceKind::City
            | PlaceKind::Town
            | PlaceKind::Village
            | PlaceKind::Hamlet
            | PlaceKind::Suburb
    )
}

/// A place of the index.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedPlace {
    pub kind: PlaceKind,
    /// [`crate::places::place_rank`]: 0 most important.
    pub rank: u8,
    pub population: Option<u32>,
    pub lat: f64,
    pub lon: f64,
    pub name: String,
}

/// A named road of the index: one name and class, a few points.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedRoad {
    pub class: RoadClass,
    pub name: String,
    /// (lat, lon).
    pub points: Vec<[f64; 2]>,
}

/// One file: the names of a square at a level.
#[derive(Debug, Clone, PartialEq)]
pub struct NameIndex {
    pub square: Square,
    pub level: NameLevel,
    /// Most important first (rank, then population).
    pub places: Vec<NamedPlace>,
    /// Largest class first, then by name.
    pub roads: Vec<NamedRoad>,
}

impl NameIndex {
    /// The file's path in a version's folder:
    /// `names/32N/448_5376_64.0.ocwnames`.
    pub fn path(&self) -> String {
        path_of(self.square, self.level)
    }
}

/// `names/32N/448_5376_64.0.ocwnames`.
pub fn path_of(sq: Square, level: NameLevel) -> String {
    format!(
        "{NAMES_DIR}/{}/{}_{}_{}.{}.ocwnames",
        sq.zone.label(),
        sq.e_km,
        sq.n_km,
        super::root::SQUARE_KM,
        level.code()
    )
}

// ---------------------------------------------------------------------
// Building.

/// The name files of a zone (its frame, its whole graph and places):
/// per square and level, squares without names left out.
pub fn build(
    frame: &UtmFrame,
    graph: Option<&RoadGraph>,
    places: Option<&Places>,
) -> Vec<NameIndex> {
    let zone = frame.zone;
    let square_of = |lat: f64, lon: f64| {
        let (e, n) = zone.forward(lat, lon);
        Square::containing(
            zone,
            (e / 1000.0).floor() as i32,
            (n / 1000.0).floor() as i32,
        )
    };
    let mut out: BTreeMap<(Square, NameLevel), NameIndex> = BTreeMap::new();
    fn file(
        out: &mut BTreeMap<(Square, NameLevel), NameIndex>,
        sq: Square,
        level: NameLevel,
    ) -> &mut NameIndex {
        out.entry((sq, level)).or_insert_with(|| NameIndex {
            square: sq,
            level,
            places: Vec::new(),
            roads: Vec::new(),
        })
    }
    if let Some(p) = places {
        for pl in p.places.iter().filter(|p| listed_kind(p.kind)) {
            let name = pl.name.trim();
            if name.is_empty() {
                continue;
            }
            let (lat, lon) = frame.unproject([f64::from(pl.pos[0]), f64::from(pl.pos[1])]);
            file(&mut out, square_of(lat, lon), NameLevel::Places)
                .places
                .push(NamedPlace {
                    kind: pl.kind,
                    rank: pl.rank,
                    population: pl.population,
                    lat,
                    lon,
                    name: name.to_owned(),
                });
        }
    }
    if let Some(g) = graph {
        // The named edges by square (of their middle), name and class.
        type Key = (Square, String, RoadClass);
        let mut groups: BTreeMap<Key, Vec<&[[f64; 2]]>> = BTreeMap::new();
        for e in &g.edges {
            let Some(name) = e.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) else {
                continue;
            };
            if e.points.len() < 2 {
                continue;
            }
            let mid = e.points[e.points.len() / 2];
            let (lat, lon) = frame.unproject(mid);
            groups
                .entry((square_of(lat, lon), name.to_owned(), e.class))
                .or_default()
                .push(&e.points);
        }
        for ((sq, name, class), lines) in groups {
            for chain in chain_lines(&lines) {
                let simple = simplify(&chain, SIMPLIFY_M);
                let points = simple
                    .iter()
                    .map(|p| {
                        let (lat, lon) = frame.unproject(*p);
                        [lat, lon]
                    })
                    .collect();
                file(&mut out, sq, NameLevel::of_class(class))
                    .roads
                    .push(NamedRoad {
                        class,
                        name: name.clone(),
                        points,
                    });
            }
        }
    }
    let mut files: Vec<NameIndex> = out.into_values().collect();
    for f in &mut files {
        normalise(f);
    }
    files
}

/// Sorts a file's places and roads (the order the readers rely on: the
/// most important first).
pub fn normalise(f: &mut NameIndex) {
    f.places.sort_by(|a, b| {
        a.rank
            .cmp(&b.rank)
            .then(b.population.unwrap_or(0).cmp(&a.population.unwrap_or(0)))
            .then(a.name.cmp(&b.name))
            .then(a.lat.total_cmp(&b.lat))
            .then(a.lon.total_cmp(&b.lon))
    });
    f.roads.sort_by(|a, b| {
        a.class
            .cmp(&b.class)
            .then(a.name.cmp(&b.name))
            .then(road_length(b).total_cmp(&road_length(a)))
            .then_with(|| a.points[0][0].total_cmp(&b.points[0][0]))
            .then_with(|| a.points[0][1].total_cmp(&b.points[0][1]))
    });
}

/// A road's length (m, on the sphere's local scale).
pub fn road_length(r: &NamedRoad) -> f64 {
    r.points
        .windows(2)
        .map(|w| metres_between(w[0], w[1]))
        .sum()
}

/// The point key of a line's end (centimetres).
fn key(p: [f64; 2]) -> (i64, i64) {
    ((p[0] * 100.0).round() as i64, (p[1] * 100.0).round() as i64)
}

/// Lines (each from one end to the other) joined end to end where exactly
/// two of them meet; the rest stay as they are. Deterministic: in the
/// order given.
pub fn chain_lines(lines: &[&[[f64; 2]]]) -> Vec<Vec<[f64; 2]>> {
    let mut ends: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, l) in lines.iter().enumerate() {
        ends.entry(key(l[0])).or_default().push(i);
        ends.entry(key(l[l.len() - 1])).or_default().push(i);
    }
    let mut used = vec![false; lines.len()];
    // The other line meeting `i` at `p` when exactly two meet there.
    let next = |p: [f64; 2], i: usize, used: &[bool]| -> Option<usize> {
        let at = ends.get(&key(p))?;
        if at.len() != 2 {
            return None;
        }
        let j = if at[0] == i { at[1] } else { at[0] };
        (j != i && !used[j]).then_some(j)
    };
    let mut out = Vec::new();
    // Starts first at ends that are not a simple joint, then whatever is
    // left (rings).
    let mut order: Vec<usize> = (0..lines.len())
        .filter(|&i| {
            let l = lines[i];
            ends[&key(l[0])].len() != 2 || ends[&key(l[l.len() - 1])].len() != 2
        })
        .collect();
    order.extend(0..lines.len());
    for start in order {
        if used[start] {
            continue;
        }
        used[start] = true;
        let mut chain: Vec<[f64; 2]> = lines[start].to_vec();
        // Forward from the end, then backward from the start.
        for forward in [true, false] {
            let mut cur = start;
            loop {
                let p = if forward {
                    chain[chain.len() - 1]
                } else {
                    chain[0]
                };
                let Some(j) = next(p, cur, &used) else { break };
                used[j] = true;
                let l = lines[j];
                let mut pts: Vec<[f64; 2]> = if key(l[0]) == key(p) {
                    l.to_vec()
                } else {
                    l.iter().rev().copied().collect()
                };
                if forward {
                    chain.extend(pts.drain(1..));
                } else {
                    pts.reverse();
                    pts.pop();
                    pts.append(&mut chain);
                    chain = pts;
                }
                cur = j;
            }
        }
        out.push(chain);
    }
    out
}

/// Douglas–Peucker: the points of `line` (metres) that keep it within
/// `tol` metres; the ends always stay.
pub fn simplify(line: &[[f64; 2]], tol: f64) -> Vec<[f64; 2]> {
    if line.len() <= 2 {
        return line.to_vec();
    }
    let mut keep = vec![false; line.len()];
    keep[0] = true;
    keep[line.len() - 1] = true;
    let mut stack = vec![(0usize, line.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (mut far, mut at) = (0.0f64, a);
        for i in a + 1..b {
            let d = segment_distance(line[i], line[a], line[b]);
            if d > far {
                far = d;
                at = i;
            }
        }
        if far > tol {
            keep[at] = true;
            stack.push((a, at));
            stack.push((at, b));
        }
    }
    line.iter()
        .zip(keep)
        .filter_map(|(p, k)| k.then_some(*p))
        .collect()
}

/// Distance of `p` from the segment `a`–`b` (metres) and the point on it.
fn segment_closest(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> (f64, [f64; 2]) {
    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dz * dz;
    let t = if len2 > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let q = [a[0] + dx * t, a[1] + dz * t];
    ((p[0] - q[0]).hypot(p[1] - q[1]), q)
}

fn segment_distance(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    segment_closest(p, a, b).0
}

// ---------------------------------------------------------------------
// Reading near a point.

/// Metres between two (lat, lon) points close to each other (a local
/// flat projection: under 0.1 % off within 100 km).
pub fn metres_between(a: [f64; 2], b: [f64; 2]) -> f64 {
    let p = crate::geo::LocalProjection::new(a[0], a[1]);
    let q = p.project(b[0], b[1]);
    q[0].hypot(q[1])
}

/// The nearest point of a road to (lat, lon): its distance (m) and the
/// point (lat, lon).
pub fn road_distance(r: &NamedRoad, lat: f64, lon: f64) -> Option<(f64, [f64; 2])> {
    let proj = crate::geo::LocalProjection::new(lat, lon);
    let pts: Vec<[f64; 2]> = r.points.iter().map(|p| proj.project(p[0], p[1])).collect();
    let mut best: Option<(f64, [f64; 2])> = None;
    let mut consider = |d: f64, q: [f64; 2]| {
        if best.is_none_or(|(b, _)| d < b) {
            best = Some((d, q));
        }
    };
    match pts.len() {
        0 => return None,
        1 => consider(pts[0][0].hypot(pts[0][1]), pts[0]),
        _ => {
            for w in pts.windows(2) {
                let (d, q) = segment_closest([0.0, 0.0], w[0], w[1]);
                consider(d, q);
            }
        }
    }
    best.map(|(d, q)| {
        let (la, lo) = proj.unproject(q);
        (d, [la, lo])
    })
}

// ---------------------------------------------------------------------
// The file.

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

fn put_zigzag(out: &mut Vec<u8>, v: i64) {
    put_varint(out, ((v << 1) ^ (v >> 63)) as u64);
}

fn micro(d: f64) -> i64 {
    (d * MICRO).round() as i64
}

/// The file's bytes.
pub fn write(f: &NameIndex) -> Vec<u8> {
    let mut strings: Vec<&str> = Vec::new();
    let mut index: HashMap<&str, u64> = HashMap::new();
    for s in f
        .places
        .iter()
        .map(|p| p.name.as_str())
        .chain(f.roads.iter().map(|r| r.name.as_str()))
    {
        if !index.contains_key(s) {
            index.insert(s, strings.len() as u64);
            strings.push(s);
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(NAMES_MAGIC);
    let sq = f.square.name();
    out.extend((sq.len() as u16).to_le_bytes());
    out.extend(sq.as_bytes());
    out.push(f.level.code());
    put_varint(&mut out, strings.len() as u64);
    for s in &strings {
        put_varint(&mut out, s.len() as u64);
        out.extend(s.as_bytes());
    }
    put_varint(&mut out, f.places.len() as u64);
    let mut last = (0i64, 0i64);
    for p in &f.places {
        out.push(p.kind.code());
        out.push(p.rank);
        put_varint(&mut out, p.population.map_or(0, |v| u64::from(v) + 1));
        let (la, lo) = (micro(p.lat), micro(p.lon));
        put_zigzag(&mut out, la - last.0);
        put_zigzag(&mut out, lo - last.1);
        last = (la, lo);
        put_varint(&mut out, index[p.name.as_str()]);
    }
    put_varint(&mut out, f.roads.len() as u64);
    let mut last = (0i64, 0i64);
    for r in &f.roads {
        out.push(class_code(r.class));
        put_varint(&mut out, index[r.name.as_str()]);
        put_varint(&mut out, r.points.len() as u64);
        for p in &r.points {
            let (la, lo) = (micro(p[0]), micro(p[1]));
            put_zigzag(&mut out, la - last.0);
            put_zigzag(&mut out, lo - last.1);
            last = (la, lo);
        }
    }
    out
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.b.len());
        let end = end.ok_or("name index: cut short")?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn varint(&mut self) -> Result<u64, String> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.u8()?;
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err("name index: a number too long".into())
    }

    fn zigzag(&mut self) -> Result<i64, String> {
        let v = self.varint()?;
        Ok(((v >> 1) as i64) ^ -((v & 1) as i64))
    }

    /// A count that cannot be more than the bytes left.
    fn count(&mut self) -> Result<usize, String> {
        let n = self.varint()?;
        if n > (self.b.len() - self.at) as u64 {
            return Err("name index: a count beyond the file".into());
        }
        Ok(n as usize)
    }
}

/// Reads a name file.
pub fn read(bytes: &[u8]) -> Result<NameIndex, String> {
    if bytes.len() > MAX_NAMES_BYTES {
        return Err("name index too large".into());
    }
    let mut r = Reader { b: bytes, at: 0 };
    let magic = r.take(8).map_err(|_| "not an OCW name index")?;
    if magic != NAMES_MAGIC {
        return Err(if magic.starts_with(b"OCWNAME") {
            super::format::NeedsUpdate::newer(format!(
                "name index {}",
                String::from_utf8_lossy(magic)
            ))
            .into()
        } else {
            "not an OCW name index (OCWNAME1)".into()
        });
    }
    let len = usize::from(u16::from_le_bytes([r.u8()?, r.u8()?]));
    let sq = std::str::from_utf8(r.take(len)?).map_err(|_| "name index: square not UTF-8")?;
    let square = Square::parse(sq).ok_or_else(|| format!("name index: {sq}: not a square"))?;
    let level = NameLevel::from_code(r.u8()?).ok_or("name index: unknown level")?;
    let n = r.count()?;
    let mut strings = Vec::with_capacity(n);
    for _ in 0..n {
        let len = r.count()?;
        let s = std::str::from_utf8(r.take(len)?).map_err(|_| "name index: a name not UTF-8")?;
        strings.push(s.to_owned());
    }
    let name = |i: u64| -> Result<String, String> {
        strings
            .get(i as usize)
            .cloned()
            .ok_or_else(|| "name index: a name out of range".into())
    };
    let deg = |v: i64| v as f64 / MICRO;
    let n = r.count()?;
    let mut places = Vec::with_capacity(n);
    let mut last = (0i64, 0i64);
    for _ in 0..n {
        let kind = PlaceKind::from_code(r.u8()?);
        let rank = r.u8()?;
        let pop = r.varint()?;
        let la = last.0 + r.zigzag()?;
        let lo = last.1 + r.zigzag()?;
        last = (la, lo);
        places.push(NamedPlace {
            kind,
            rank,
            population: (pop > 0).then(|| (pop - 1).min(u64::from(u32::MAX)) as u32),
            lat: deg(la),
            lon: deg(lo),
            name: name(r.varint()?)?,
        });
    }
    let n = r.count()?;
    let mut roads = Vec::with_capacity(n);
    let mut last = (0i64, 0i64);
    for _ in 0..n {
        let class = *CLASSES
            .get(usize::from(r.u8()?))
            .ok_or("name index: unknown road class")?;
        let name = name(r.varint()?)?;
        let k = r.count()?;
        let mut points = Vec::with_capacity(k);
        for _ in 0..k {
            let la = last.0 + r.zigzag()?;
            let lo = last.1 + r.zigzag()?;
            last = (la, lo);
            points.push([deg(la), deg(lo)]);
        }
        if points.is_empty() {
            return Err("name index: a road without points".into());
        }
        roads.push(NamedRoad {
            class,
            name,
            points,
        });
    }
    Ok(NameIndex {
        square,
        level,
        places,
        roads,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::UtmZone;
    use crate::graph::{Edge, EdgeId, Oneway, VertexId};
    use crate::places::{OsmElement, Place, place_rank};

    fn frame() -> UtmFrame {
        UtmFrame {
            zone: UtmZone::parse("32N").unwrap(),
            easting0: 454_000.0,
            northing0: 5_414_000.0,
        }
    }

    fn edge(id: u64, pts: Vec<[f64; 2]>, class: RoadClass, name: Option<&str>) -> Edge {
        Edge {
            id: EdgeId(id),
            from: VertexId(0),
            to: VertexId(1),
            points: pts,
            class,
            name: name.map(Into::into),
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: id as i64,
            profile: Vec::new(),
        }
    }

    fn place(name: &str, kind: PlaceKind, pos: [f32; 2], population: Option<u32>) -> Place {
        Place {
            kind,
            rank: place_rank(kind, None, population),
            pos,
            name: name.into(),
            names: Vec::new(),
            population,
            capital: None,
            area: false,
            element: OsmElement::Node,
            osm_id: 1,
        }
    }

    fn graph() -> RoadGraph {
        RoadGraph {
            vertices: Vec::new(),
            edges: vec![
                // The Hauptstrasse in three pieces (one reversed), with a
                // bend that the simplification keeps and a wiggle it drops.
                edge(
                    1,
                    vec![[0.0, 0.0], [500.0, 2.0], [1000.0, 0.0]],
                    RoadClass::Primary,
                    Some("Hauptstrasse"),
                ),
                edge(
                    2,
                    vec![[2000.0, 500.0], [1000.0, 0.0]],
                    RoadClass::Primary,
                    Some("Hauptstrasse"),
                ),
                edge(
                    3,
                    vec![[2000.0, 500.0], [3000.0, 500.0]],
                    RoadClass::Primary,
                    Some("Hauptstrasse"),
                ),
                edge(
                    4,
                    vec![[0.0, 100.0], [0.0, 900.0]],
                    RoadClass::Residential,
                    Some("Bea-Weg"),
                ),
                edge(
                    5,
                    vec![[50.0, 100.0], [50.0, 900.0]],
                    RoadClass::Track,
                    None,
                ),
                // Far in another square (east beyond 64 km lines).
                edge(
                    6,
                    vec![[60_000.0, 0.0], [61_000.0, 0.0]],
                    RoadClass::Tertiary,
                    Some("Cora-Allee"),
                ),
            ],
            boundary_vertices: Default::default(),
        }
    }

    fn places() -> Places {
        Places::new(vec![
            place("Ada Town", PlaceKind::Town, [100.0, -100.0], Some(12_000)),
            place("Bea Weiler", PlaceKind::Hamlet, [900.0, 300.0], None),
            place("Hof Dora", PlaceKind::IsolatedDwelling, [10.0, 10.0], None),
            place(
                "Grand Ville",
                PlaceKind::City,
                [2000.0, 2000.0],
                Some(300_000),
            ),
        ])
    }

    /// Spec 4.7.5 E4: a zone's names per square and level – places by
    /// size (isolated dwellings left out), the major roads with them, the
    /// streets apart, unnamed roads left out, edges of one name chained
    /// and simplified.
    #[test]
    fn a_zones_names_by_square_and_level() {
        let f = build(&frame(), Some(&graph()), Some(&places()));
        let names: Vec<String> = f.iter().map(NameIndex::path).collect();
        assert_eq!(
            names,
            [
                "names/32N/448_5376_64.0.ocwnames",
                "names/32N/448_5376_64.1.ocwnames",
                "names/32N/512_5376_64.1.ocwnames",
            ]
        );
        let top = &f[0];
        let p: Vec<&str> = top.places.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(p, ["Grand Ville", "Ada Town", "Bea Weiler"]);
        assert_eq!(top.places[1].population, Some(12_000));
        assert_eq!(top.roads.len(), 1, "the Hauptstrasse chained into one");
        let h = &top.roads[0];
        assert_eq!(h.name, "Hauptstrasse");
        assert_eq!(h.class, RoadClass::Primary);
        assert_eq!(h.points.len(), 4, "the 2 m wiggle dropped, the bends kept");
        // On the ground (the projection's scale and the sphere: within 0.5 %).
        let want = 1000.0 + 500f64.hypot(1000.0) + 1000.0;
        assert!(
            (road_length(h) - want).abs() < want * 0.005,
            "{}",
            road_length(h)
        );
        assert_eq!(f[1].roads.len(), 1);
        assert_eq!(f[1].roads[0].name, "Bea-Weg");
        assert!(f[1].places.is_empty());
        assert_eq!(f[2].roads[0].name, "Cora-Allee");
    }

    #[test]
    fn the_file_round_trips_within_a_decimetre() {
        for f in build(&frame(), Some(&graph()), Some(&places())) {
            let bytes = write(&f);
            let back = read(&bytes).unwrap();
            assert_eq!(back.square, f.square);
            assert_eq!(back.level, f.level);
            assert_eq!(back.places.len(), f.places.len());
            assert_eq!(back.roads.len(), f.roads.len());
            for (a, b) in back.places.iter().zip(&f.places) {
                assert_eq!(
                    (&a.name, a.kind, a.rank, a.population),
                    (&b.name, b.kind, b.rank, b.population)
                );
                assert!(metres_between([a.lat, a.lon], [b.lat, b.lon]) < 0.1);
            }
            for (a, b) in back.roads.iter().zip(&f.roads) {
                assert_eq!((&a.name, a.class), (&b.name, b.class));
                for (p, q) in a.points.iter().zip(&b.points) {
                    assert!(metres_between(*p, *q) < 0.1);
                }
            }
            // The same input gives the same bytes.
            assert_eq!(write(&back), bytes);
        }
    }

    #[test]
    fn damaged_files_are_refused() {
        let f = &build(&frame(), Some(&graph()), Some(&places()))[0];
        let bytes = write(f);
        for n in 0..bytes.len() {
            assert!(read(&bytes[..n]).is_err(), "cut at {n}");
        }
        let mut newer = bytes.clone();
        newer[7] = b'2';
        assert!(read(&newer).unwrap_err().contains("please update"));
        assert!(read(b"not a names file at all").is_err());
    }

    #[test]
    fn the_nearest_point_of_a_road() {
        let f = &build(&frame(), Some(&graph()), Some(&places()))[0];
        let h = &f.roads[0];
        // 120 m south of the Hauptstrasse's first piece.
        let (lat, lon) = frame().unproject([300.0, 120.0]);
        let (d, at) = road_distance(h, lat, lon).unwrap();
        assert!((d - 120.0).abs() < 1.0, "{d}");
        let on = frame().project(at[0], at[1]);
        assert!((on[0] - 300.0).abs() < 1.0 && on[1].abs() < 2.0, "{on:?}");
    }

    #[test]
    fn chains_join_only_simple_joints() {
        let a: &[[f64; 2]] = &[[0.0, 0.0], [1.0, 0.0]];
        let b: &[[f64; 2]] = &[[1.0, 0.0], [2.0, 0.0]];
        let c: &[[f64; 2]] = &[[1.0, 0.0], [1.0, 1.0]];
        // Three meet at (1, 0): nothing joined.
        assert_eq!(chain_lines(&[a, b, c]).len(), 3);
        // Two: joined, in order.
        let j = chain_lines(&[b, a]);
        assert_eq!(j.len(), 1);
        assert_eq!(j[0], vec![[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]]);
        // A ring is one chain.
        let d: &[[f64; 2]] = &[[2.0, 0.0], [0.0, 0.0]];
        assert_eq!(chain_lines(&[a, b, d]).len(), 1);
    }
}
