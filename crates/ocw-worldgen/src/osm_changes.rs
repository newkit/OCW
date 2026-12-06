//! The OSM changes between two builds (spec 4.7.4 S-3d, step 1 of the
//! incremental world build): which objects changed – from OSM change files
//! (`.osc` / `.osc.gz`, e.g. Geofabrik's daily diffs) or by comparing two
//! extracts object by object – and where: each changed object's old and
//! new geometry, read from the old and the new extract, reduced to what
//! the build can see change.
//!
//! - A **node** counts when it moved, appeared, went or its tags changed
//!   (tags the builder never reads – notes, sources, wiki links, contact
//!   data, opening hours – do not count): its old and new places.
//! - A **way** counts when it changed or one of its nodes did. With the
//!   same tags only its changed segments count – each group of segments
//!   that differ (by their end points) is a box around the old and the new
//!   segments, which holds the strip of land between them; with other tags
//!   (or created, deleted) the whole way old and new, and a closed way
//!   also its area (the box of its ring).
//! - A **relation** counts when its tags or its member list changed (a
//!   member's own geometry is that member's change): its members' lines
//!   old and new, and a multipolygon also its area. Member geometry that
//!   is not in the extracts (outside the region) is left out.
//!
//! The geometry is in degrees (lat, lon); [`crate::incremental`] projects it
//! and turns it into dirty tiles.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::osm::par_elements;

/// The ids of changed objects, as a change file or an extract comparison
/// gives them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedIds {
    pub nodes: BTreeSet<i64>,
    pub ways: BTreeSet<i64>,
    pub relations: BTreeSet<i64>,
    /// Objects created, modified and deleted (as the change file says; an
    /// extract comparison counts by presence).
    pub created: usize,
    pub modified: usize,
    pub deleted: usize,
}

impl ChangedIds {
    pub fn len(&self) -> usize {
        self.nodes.len() + self.ways.len() + self.relations.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn merge(&mut self, o: ChangedIds) {
        self.nodes.extend(o.nodes);
        self.ways.extend(o.ways);
        self.relations.extend(o.relations);
        self.created += o.created;
        self.modified += o.modified;
        self.deleted += o.deleted;
    }
}

/// The value of attribute `name` in an XML start tag's text.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    loop {
        let at = rest.find(name)?;
        let before = rest[..at].chars().last();
        let after = &rest[at + name.len()..];
        let after_trim = after.trim_start();
        if before.is_some_and(char::is_whitespace) && after_trim.starts_with('=') {
            let v = after_trim[1..].trim_start();
            let q = v.chars().next()?;
            if q == '"' || q == '\'' {
                let end = v[1..].find(q)?;
                return Some(&v[1..1 + end]);
            }
            return None;
        }
        rest = after;
    }
}

/// The changed ids of an OSM change file's text (`<osmChange>` with
/// `<create>`, `<modify>`, `<delete>` sections of nodes, ways and
/// relations).
pub fn parse_osc(text: &str) -> Result<ChangedIds, String> {
    #[derive(Clone, Copy)]
    enum Action {
        None,
        Create,
        Modify,
        Delete,
    }
    let mut out = ChangedIds::default();
    let mut action = Action::None;
    let mut rest = text;
    let mut seen_root = false;
    while let Some(start) = rest.find('<') {
        rest = &rest[start + 1..];
        if let Some(after) = rest.strip_prefix("!--") {
            let end = after.find("-->").ok_or("unterminated comment")?;
            rest = &after[end + 3..];
            continue;
        }
        let end = rest.find('>').ok_or("unterminated tag")?;
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            if matches!(name.trim(), "create" | "modify" | "delete") {
                action = Action::None;
            }
            continue;
        }
        let name = tag
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        match name {
            "osmChange" => seen_root = true,
            "create" => action = Action::Create,
            "modify" => action = Action::Modify,
            "delete" => action = Action::Delete,
            "node" | "way" | "relation" => {
                if matches!(action, Action::None) {
                    return Err(format!("<{name}> outside create / modify / delete"));
                }
                let id: i64 = attr(tag, "id")
                    .ok_or_else(|| format!("<{name}> without id"))?
                    .parse()
                    .map_err(|e| format!("<{name}> id: {e}"))?;
                let new = match name {
                    "node" => out.nodes.insert(id),
                    "way" => out.ways.insert(id),
                    _ => out.relations.insert(id),
                };
                if new {
                    match action {
                        Action::Create => out.created += 1,
                        Action::Modify => out.modified += 1,
                        Action::Delete => out.deleted += 1,
                        Action::None => {}
                    }
                }
            }
            _ => {}
        }
    }
    if !seen_root {
        return Err("not an OSM change file (no <osmChange>)".into());
    }
    Ok(out)
}

/// Inflates gzip data (one or more members).
pub fn gunzip(mut b: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while !b.is_empty() {
        if b.len() < 18 || b[0] != 0x1f || b[1] != 0x8b || b[2] != 8 {
            return Err("not gzip data".into());
        }
        let flags = b[3];
        let mut at = 10;
        if flags & 4 != 0 {
            let n = usize::from(u16::from_le_bytes([b[at], b[at + 1]]));
            at += 2 + n;
        }
        for bit in [8u8, 16] {
            if flags & bit != 0 {
                let z = b[at.min(b.len())..]
                    .iter()
                    .position(|&c| c == 0)
                    .ok_or("gzip: unterminated header field")?;
                at += z + 1;
            }
        }
        if flags & 2 != 0 {
            at += 2;
        }
        if at >= b.len() {
            return Err("gzip: truncated".into());
        }
        let (data, used) = inflate_raw(&b[at..])?;
        out.extend_from_slice(&data);
        // The member's trailer: CRC-32 and size.
        let next = at + used + 8;
        if next > b.len() {
            return Err("gzip: truncated trailer".into());
        }
        b = &b[next..];
    }
    Ok(out)
}

/// A raw deflate stream: its data and how many input bytes it used.
fn inflate_raw(input: &[u8]) -> Result<(Vec<u8>, usize), String> {
    use miniz_oxide::inflate::TINFLStatus;
    use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};
    let mut d = DecompressorOxide::new();
    let mut out = vec![0u8; input.len().saturating_mul(4).max(1 << 16)];
    let (mut inp, mut pos) = (0usize, 0usize);
    loop {
        let (status, read, written) = decompress(
            &mut d,
            &input[inp..],
            &mut out,
            pos,
            inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
        );
        inp += read;
        pos += written;
        match status {
            TINFLStatus::Done => {
                out.truncate(pos);
                return Ok((out, inp));
            }
            TINFLStatus::HasMoreOutput => {
                let n = out.len() * 2;
                out.resize(n, 0);
            }
            s => return Err(format!("gzip: inflate failed ({s:?})")),
        }
    }
}

/// The changed ids of a change file (`.osc`, or gzip-compressed).
pub fn read_osc(path: &Path) -> Result<ChangedIds, String> {
    let mut raw = Vec::new();
    std::fs::File::open(path)
        .and_then(|mut f| f.read_to_end(&mut raw))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let bytes = if raw.starts_with(&[0x1f, 0x8b]) {
        gunzip(&raw).map_err(|e| format!("{}: {e}", path.display()))?
    } else {
        raw
    };
    let text = String::from_utf8(bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_osc(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Tag keys the world builder never reads: a change of only these does not
/// change the world.
pub fn ignored_key(k: &str) -> bool {
    const KEYS: &[&str] = &[
        "note",
        "fixme",
        "FIXME",
        "description",
        "source",
        "check_date",
        "survey:date",
        "wikidata",
        "wikipedia",
        "wikimedia_commons",
        "image",
        "mapillary",
        "website",
        "url",
        "phone",
        "fax",
        "email",
        "opening_hours",
        "created_by",
    ];
    const PREFIXES: &[&str] = &[
        "source:",
        "note:",
        "fixme:",
        "check_date:",
        "contact:",
        "opening_hours:",
        "description:",
    ];
    const SUFFIXES: &[&str] = &[":wikidata", ":wikipedia"];
    KEYS.contains(&k)
        || PREFIXES.iter().any(|p| k.starts_with(p))
        || SUFFIXES.iter().any(|s| k.ends_with(s))
}

/// The tags the builder can see.
pub type SeenTags = BTreeMap<String, String>;

fn seen<'a>(tags: impl Iterator<Item = (&'a str, &'a str)>) -> SeenTags {
    tags.filter(|(k, _)| !ignored_key(k))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// A stable 64-bit hash of an object's content (FNV-1a).
fn fnv(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
}

fn tags_hash<'a>(h: &mut u64, tags: impl Iterator<Item = (&'a str, &'a str)>) {
    let mut t: Vec<(&str, &str)> = tags.collect();
    t.sort_unstable();
    for (k, v) in t {
        fnv(h, k.as_bytes());
        fnv(h, &[0]);
        fnv(h, v.as_bytes());
        fnv(h, &[1]);
    }
}

/// (kind 0 node / 1 way / 2 relation, id, content hash), sorted.
fn content_hashes(paths: &[PathBuf]) -> Result<Vec<(u8, i64, u64)>, String> {
    let mut all = Vec::new();
    for p in paths {
        let v = par_elements(p, |el, out| {
            let mut h = 0xcbf2_9ce4_8422_2325u64;
            let (kind, id) = match el {
                osmpbf::Element::Node(n) => {
                    fnv(&mut h, &n.decimicro_lat().to_le_bytes());
                    fnv(&mut h, &n.decimicro_lon().to_le_bytes());
                    tags_hash(&mut h, n.tags());
                    (0, n.id())
                }
                osmpbf::Element::DenseNode(n) => {
                    fnv(&mut h, &n.decimicro_lat().to_le_bytes());
                    fnv(&mut h, &n.decimicro_lon().to_le_bytes());
                    tags_hash(&mut h, n.tags());
                    (0, n.id())
                }
                osmpbf::Element::Way(w) => {
                    for r in w.refs() {
                        fnv(&mut h, &r.to_le_bytes());
                    }
                    tags_hash(&mut h, w.tags());
                    (1, w.id())
                }
                osmpbf::Element::Relation(r) => {
                    for m in r.members() {
                        let kind: u8 = match m.member_type {
                            osmpbf::RelMemberType::Node => 0,
                            osmpbf::RelMemberType::Way => 1,
                            osmpbf::RelMemberType::Relation => 2,
                        };
                        fnv(&mut h, &[kind]);
                        fnv(&mut h, &m.member_id.to_le_bytes());
                        fnv(&mut h, m.role().unwrap_or("").as_bytes());
                    }
                    tags_hash(&mut h, r.tags());
                    (2, r.id())
                }
            };
            out.push((kind, id, h));
        })
        .map_err(|e| format!("{}: {e}", p.display()))?;
        all.extend(v);
    }
    all.sort_unstable();
    all.dedup_by_key(|x| (x.0, x.1));
    Ok(all)
}

/// The changed ids of two extracts (sets of PBF files of the same area):
/// every object whose content (place, nodes, members, tags) differs or
/// that is in one only.
pub fn compare_extracts(old: &[PathBuf], new: &[PathBuf]) -> Result<ChangedIds, String> {
    let a = content_hashes(old)?;
    let b = content_hashes(new)?;
    let mut out = ChangedIds::default();
    let mut add = |kind: u8, id: i64| match kind {
        0 => out.nodes.insert(id),
        1 => out.ways.insert(id),
        _ => out.relations.insert(id),
    };
    let (mut i, mut j) = (0, 0);
    let (mut created, mut modified, mut deleted) = (0, 0, 0);
    while i < a.len() || j < b.len() {
        let ka = a.get(i).map(|x| (x.0, x.1));
        let kb = b.get(j).map(|x| (x.0, x.1));
        match (ka, kb) {
            (Some(x), Some(y)) if x == y => {
                if a[i].2 != b[j].2 {
                    add(x.0, x.1);
                    modified += 1;
                }
                i += 1;
                j += 1;
            }
            (Some(x), Some(y)) if x < y => {
                add(x.0, x.1);
                deleted += 1;
                i += 1;
            }
            (Some(x), None) => {
                add(x.0, x.1);
                deleted += 1;
                i += 1;
            }
            (_, Some(y)) => {
                add(y.0, y.1);
                created += 1;
                j += 1;
            }
            (None, None) => break,
        }
    }
    out.created = created;
    out.modified = modified;
    out.deleted = deleted;
    Ok(out)
}

/// A relation's members: kind (0 node, 1 way, 2 relation), id, role.
pub type Members = Vec<(u8, i64, String)>;

/// What one side (old or new extract) holds of the changed objects.
#[derive(Debug, Clone, Default)]
pub struct Side {
    pub nodes: HashMap<i64, (f64, f64)>,
    pub node_tags: HashMap<i64, SeenTags>,
    pub ways: HashMap<i64, (Vec<i64>, SeenTags)>,
    /// Members (kind 0 node / 1 way / 2 relation, id, role) and tags.
    pub relations: HashMap<i64, (Members, SeenTags)>,
}

impl Side {
    /// Reads from `paths` what the changes need: the changed relations,
    /// the ways that changed, hold a changed node or belong to a changed
    /// relation, and the places of their nodes and of the changed nodes.
    pub fn read(paths: &[PathBuf], ids: &ChangedIds) -> Result<Self, String> {
        let mut s = Side::default();
        let err = |p: &Path, e: crate::osm::OsmError| format!("{}: {e}", p.display());
        for p in paths {
            let rels = par_elements(p, |el, out| {
                if let osmpbf::Element::Relation(r) = el
                    && ids.relations.contains(&r.id())
                {
                    let members: Vec<(u8, i64, String)> = r
                        .members()
                        .map(|m| {
                            let k = match m.member_type {
                                osmpbf::RelMemberType::Node => 0,
                                osmpbf::RelMemberType::Way => 1,
                                osmpbf::RelMemberType::Relation => 2,
                            };
                            (k, m.member_id, m.role().unwrap_or("").to_string())
                        })
                        .collect();
                    out.push((r.id(), (members, seen(r.tags()))));
                }
            })
            .map_err(|e| err(p, e))?;
            s.relations.extend(rels);
        }
        let member_ways: HashSet<i64> = s
            .relations
            .values()
            .flat_map(|(m, _)| m.iter().filter(|m| m.0 == 1).map(|m| m.1))
            .collect();
        for p in paths {
            let ways = par_elements(p, |el, out| {
                if let osmpbf::Element::Way(w) = el {
                    let id = w.id();
                    let wanted = ids.ways.contains(&id)
                        || member_ways.contains(&id)
                        || w.refs().any(|r| ids.nodes.contains(&r));
                    if wanted {
                        out.push((id, (w.refs().collect::<Vec<i64>>(), seen(w.tags()))));
                    }
                }
            })
            .map_err(|e| err(p, e))?;
            s.ways.extend(ways);
        }
        let mut need: HashSet<i64> = ids.nodes.iter().copied().collect();
        need.extend(s.ways.values().flat_map(|(n, _)| n.iter().copied()));
        need.extend(
            s.relations
                .values()
                .flat_map(|(m, _)| m.iter().filter(|m| m.0 == 0).map(|m| m.1)),
        );
        for p in paths {
            let nodes = par_elements(p, |el, out| {
                let (id, lat, lon, tags) = match el {
                    osmpbf::Element::Node(n) => (n.id(), n.lat(), n.lon(), seen(n.tags())),
                    osmpbf::Element::DenseNode(n) => (n.id(), n.lat(), n.lon(), seen(n.tags())),
                    _ => return,
                };
                if need.contains(&id) {
                    out.push((id, lat, lon, ids.nodes.contains(&id).then_some(tags)));
                }
            })
            .map_err(|e| err(p, e))?;
            for (id, lat, lon, tags) in nodes {
                s.nodes.insert(id, (lat, lon));
                if let Some(t) = tags {
                    s.node_tags.insert(id, t);
                }
            }
        }
        Ok(s)
    }

    fn line(&self, nodes: &[i64]) -> Vec<(f64, f64)> {
        nodes
            .iter()
            .filter_map(|n| self.nodes.get(n).copied())
            .collect()
    }
}

/// A piece of changed geometry, in degrees (lat, lon).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "points", rename_all = "lowercase")]
pub enum Shape {
    /// Points: what is near them changed.
    Points(Vec<(f64, f64)>),
    /// A polyline: what is near it changed.
    Line(Vec<(f64, f64)>),
    /// The box of the points and everything in it changed.
    Area(Vec<(f64, f64)>),
}

/// One changed object and where it changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangedObject {
    /// "node", "way", "relation".
    pub kind: String,
    pub id: i64,
    /// Why it counts ("moved", "tags", "segments", "created", …).
    pub why: String,
    pub shapes: Vec<Shape>,
    /// It can change a road's height profile (spec 4.3): a road, a
    /// waterway or water (bridge detection), a bridge, tunnel, layer,
    /// embankment or cutting, a railway – before or after the change. Only
    /// such changes touch the through-roads of the dirty-tile rule; every
    /// change dirties its context.
    #[serde(default)]
    pub roads: bool,
}

/// Tags that can change a road's height profile.
pub fn touches_roads(t: &SeenTags) -> bool {
    const KEYS: &[&str] = &[
        "highway",
        "waterway",
        "water",
        "bridge",
        "tunnel",
        "layer",
        "embankment",
        "cutting",
        "railway",
        "junction",
        "bridge:structure",
    ];
    KEYS.iter().any(|k| t.contains_key(*k))
        || t.get("natural").is_some_and(|v| v == "water")
        || t.get("man_made")
            .is_some_and(|v| matches!(v.as_str(), "bridge" | "embankment" | "dyke"))
}

/// The changes between two builds: counts and the changed objects with
/// their geometry (what `world-builder osm-changes` writes).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Changes {
    pub format: u32,
    /// Where the ids came from ("3 change files", "extracts compared").
    pub source: String,
    pub ids: ChangedIds,
    /// Changed objects the builder cannot see (only ignored tags, a
    /// version bump, an untagged node that did not move).
    pub unseen: usize,
    pub objects: Vec<ChangedObject>,
}

pub const CHANGES_FORMAT: u32 = 1;

impl Changes {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("serialisable")
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let c: Self = serde_json::from_str(text).map_err(|e| format!("changes: {e}"))?;
        if c.format != CHANGES_FORMAT {
            return Err(format!("changes format {} is not supported", c.format));
        }
        Ok(c)
    }
}

/// Segments of a polyline as point pairs (bit-exact keys).
type SegKey = ((u64, u64), (u64, u64));

fn key(p: (f64, f64)) -> (u64, u64) {
    (p.0.to_bits(), p.1.to_bits())
}

fn segments(line: &[(f64, f64)]) -> Vec<((f64, f64), (f64, f64))> {
    if line.len() == 1 {
        return vec![(line[0], line[0])];
    }
    line.windows(2).map(|w| (w[0], w[1])).collect()
}

fn seg_key(s: &((f64, f64), (f64, f64))) -> SegKey {
    let (a, b) = (key(s.0), key(s.1));
    if a <= b { (a, b) } else { (b, a) }
}

/// The groups of segments that differ between two versions of a line:
/// segments in one version only, grouped by shared end points (a moved
/// node's two old and two new segments are one group), each as the points
/// of its segments.
pub fn changed_segment_groups(old: &[(f64, f64)], new: &[(f64, f64)]) -> Vec<Vec<(f64, f64)>> {
    let so = segments(old);
    let sn = segments(new);
    let ko: HashSet<SegKey> = so.iter().map(seg_key).collect();
    let kn: HashSet<SegKey> = sn.iter().map(seg_key).collect();
    let diff: Vec<((f64, f64), (f64, f64))> = so
        .iter()
        .filter(|s| !kn.contains(&seg_key(s)))
        .chain(sn.iter().filter(|s| !ko.contains(&seg_key(s))))
        .copied()
        .collect();
    // Union-find over the differing segments by shared end points.
    let mut parent: Vec<usize> = (0..diff.len()).collect();
    fn find(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let mut by_point: HashMap<(u64, u64), usize> = HashMap::new();
    for (i, s) in diff.iter().enumerate() {
        for p in [s.0, s.1] {
            match by_point.get(&key(p)) {
                Some(&j) => {
                    let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                    parent[a] = b;
                }
                None => {
                    by_point.insert(key(p), i);
                }
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<(f64, f64)>> = BTreeMap::new();
    for (i, s) in diff.iter().enumerate() {
        let r = find(&mut parent, i);
        let g = groups.entry(r).or_default();
        g.push(s.0);
        g.push(s.1);
    }
    groups.into_values().collect()
}

fn closed(nodes: &[i64]) -> bool {
    nodes.len() > 3 && nodes.first() == nodes.last()
}

/// The changed objects of `ids` with their geometry from the two sides.
pub fn changed_objects(ids: &ChangedIds, old: &Side, new: &Side) -> (Vec<ChangedObject>, usize) {
    let mut out = Vec::new();
    let mut unseen = 0;
    let obj = |kind: &str, id: i64, why: &str, shapes: Vec<Shape>, roads: bool| ChangedObject {
        kind: kind.into(),
        id,
        why: why.into(),
        shapes,
        roads,
    };
    let roads_of = |a: Option<&SeenTags>, b: Option<&SeenTags>| {
        a.is_some_and(touches_roads) || b.is_some_and(touches_roads)
    };
    for &id in &ids.nodes {
        let (a, b) = (old.nodes.get(&id), new.nodes.get(&id));
        let (ta, tb) = (old.node_tags.get(&id), new.node_tags.get(&id));
        let why = match (a, b) {
            (None, None) => {
                unseen += 1;
                continue;
            }
            (None, Some(_)) => "created",
            (Some(_), None) => "deleted",
            (Some(p), Some(q)) if p != q => "moved",
            _ if ta != tb => "tags",
            _ => {
                unseen += 1;
                continue;
            }
        };
        // An untagged node created or deleted is part of a way, whose own
        // change places it.
        if matches!(why, "created" | "deleted")
            && ta.is_none_or(SeenTags::is_empty)
            && tb.is_none_or(SeenTags::is_empty)
        {
            unseen += 1;
            continue;
        }
        let pts: Vec<(f64, f64)> = a.into_iter().chain(b).copied().collect();
        out.push(obj(
            "node",
            id,
            why,
            vec![Shape::Points(pts)],
            roads_of(ta, tb),
        ));
    }
    // Ways: the changed ones and those with a changed node.
    let mut way_ids: BTreeSet<i64> = ids.ways.clone();
    for side in [old, new] {
        for (&id, (nodes, _)) in &side.ways {
            if nodes.iter().any(|n| ids.nodes.contains(n)) {
                way_ids.insert(id);
            }
        }
    }
    for id in way_ids {
        let (a, b) = (old.ways.get(&id), new.ways.get(&id));
        let roads = roads_of(a.map(|w| &w.1), b.map(|w| &w.1));
        let la = a.map(|w| old.line(&w.0)).unwrap_or_default();
        let lb = b.map(|w| new.line(&w.0)).unwrap_or_default();
        let whole = |why: &str| {
            let mut shapes = Vec::new();
            for (w, l) in [(a, &la), (b, &lb)] {
                if let Some(w) = w
                    && !l.is_empty()
                {
                    shapes.push(Shape::Line(l.clone()));
                    if closed(&w.0) && !w.1.is_empty() {
                        shapes.push(Shape::Area(l.clone()));
                    }
                }
            }
            obj("way", id, why, shapes, roads)
        };
        let o = match (a, b) {
            (None, None) => {
                unseen += 1;
                continue;
            }
            (None, Some(_)) => whole("created"),
            (Some(_), None) => whole("deleted"),
            (Some(x), Some(y)) if x.1 != y.1 => whole("tags"),
            _ => {
                let groups = changed_segment_groups(&la, &lb);
                if groups.is_empty() {
                    unseen += 1;
                    continue;
                }
                obj(
                    "way",
                    id,
                    "segments",
                    groups.into_iter().map(Shape::Area).collect(),
                    roads,
                )
            }
        };
        if o.shapes.is_empty() {
            unseen += 1;
            continue;
        }
        out.push(o);
    }
    for &id in &ids.relations {
        let (a, b) = (old.relations.get(&id), new.relations.get(&id));
        let why = match (a, b) {
            (None, None) => {
                unseen += 1;
                continue;
            }
            (None, Some(_)) => "created",
            (Some(_), None) => "deleted",
            (Some(x), Some(y)) if x.1 != y.1 => "tags",
            (Some(x), Some(y)) if x.0 != y.0 => "members",
            _ => {
                unseen += 1;
                continue;
            }
        };
        // Only the members added or removed when only the list changed (a
        // member's own geometry is that member's change).
        let only: Option<BTreeSet<(u8, i64)>> = match (why, a, b) {
            ("members", Some(x), Some(y)) => {
                let sx: BTreeSet<(u8, i64)> = x.0.iter().map(|m| (m.0, m.1)).collect();
                let sy: BTreeSet<(u8, i64)> = y.0.iter().map(|m| (m.0, m.1)).collect();
                Some(sx.symmetric_difference(&sy).copied().collect())
            }
            _ => None,
        };
        let roads = roads_of(a.map(|r| &r.1), b.map(|r| &r.1));
        let mut shapes = Vec::new();
        for (side, r) in [(old, a), (new, b)] {
            let Some((members, tags)) = r else { continue };
            let area = tags.get("type").map(String::as_str) == Some("multipolygon");
            let mut all = Vec::new();
            for (k, mid, _) in members {
                if only.as_ref().is_some_and(|o| !o.contains(&(*k, *mid))) {
                    continue;
                }
                match k {
                    0 => {
                        if let Some(&p) = side.nodes.get(mid) {
                            shapes.push(Shape::Points(vec![p]));
                            all.push(p);
                        }
                    }
                    1 => {
                        if let Some((nodes, _)) = side.ways.get(mid) {
                            let l = side.line(nodes);
                            if !l.is_empty() {
                                all.extend(l.iter().copied());
                                shapes.push(Shape::Line(l));
                            }
                        }
                    }
                    _ => {}
                }
            }
            if area && !all.is_empty() {
                shapes.push(Shape::Area(all));
            }
        }
        if shapes.is_empty() {
            unseen += 1;
            continue;
        }
        out.push(obj("relation", id, why, shapes, roads));
    }
    (out, unseen)
}

/// The changes between two extracts: their ids from the change files
/// `osc` (or, without any, from comparing the extracts), their geometry
/// from both.
pub fn changes(old: &[PathBuf], new: &[PathBuf], osc: &[PathBuf]) -> Result<Changes, String> {
    let (ids, source) = if osc.is_empty() {
        (compare_extracts(old, new)?, "extracts compared".to_string())
    } else {
        let mut ids = ChangedIds::default();
        for f in osc {
            ids.merge(read_osc(f)?);
        }
        (ids, format!("{} change file(s)", osc.len()))
    };
    let a = Side::read(old, &ids)?;
    let b = Side::read(new, &ids)?;
    let (objects, unseen) = changed_objects(&ids, &a, &b);
    Ok(Changes {
        format: CHANGES_FORMAT,
        source,
        ids,
        unseen,
        objects,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OSC: &str = r#"<?xml version='1.0' encoding='UTF-8'?>
<osmChange version="0.6" generator="Made-up generator">
  <!-- a comment with <node id="99"> inside -->
  <modify>
    <node id="10" version="2" lat="48.5" lon="8.1"><tag k="natural" v="tree"/></node>
    <way id="20" version="3"><nd ref="10"/><nd ref="11"/><tag k="highway" v="track"/></way>
  </modify>
  <create>
    <node id="-1" version="1" lat="48.6" lon="8.2"/>
    <relation id="30" version="1"><member type="way" ref="20" role="outer"/></relation>
  </create>
  <delete>
    <way id='21' version='4'/>
    <node id="11" version="5"/>
  </delete>
</osmChange>"#;

    #[test]
    fn a_change_file_gives_the_ids_and_actions() {
        let c = parse_osc(OSC).unwrap();
        assert_eq!(c.nodes, BTreeSet::from([-1, 10, 11]));
        assert_eq!(c.ways, BTreeSet::from([20, 21]));
        assert_eq!(c.relations, BTreeSet::from([30]));
        assert_eq!((c.created, c.modified, c.deleted), (2, 2, 2));
        assert!(parse_osc("<osm><node id='1'/></osm>").is_err());
        assert!(parse_osc("<osmChange><node id='1'/></osmChange>").is_err());
    }

    #[test]
    fn gzip_members_are_read() {
        // Two members, each a stored (uncompressed) deflate block.
        fn member(data: &[u8]) -> Vec<u8> {
            let mut m = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255];
            m.push(1); // final block, stored
            m.extend((data.len() as u16).to_le_bytes());
            m.extend((!(data.len() as u16)).to_le_bytes());
            m.extend_from_slice(data);
            m.extend([0u8; 8]);
            m
        }
        let mut gz = member(b"<osmChange><modify>");
        gz.extend(member(b"<node id='5'/></modify></osmChange>"));
        let text = String::from_utf8(gunzip(&gz).unwrap()).unwrap();
        assert_eq!(parse_osc(&text).unwrap().nodes, BTreeSet::from([5]));
        // A real deflate stream.
        let data = OSC.repeat(20);
        let deflated = miniz_oxide::deflate::compress_to_vec(data.as_bytes(), 6);
        let mut m = vec![0x1f, 0x8b, 8, 8, 0, 0, 0, 0, 0, 255];
        m.extend(b"name.osc\0");
        m.extend(deflated);
        m.extend([0u8; 8]);
        assert_eq!(gunzip(&m).unwrap(), data.as_bytes());
        assert!(gunzip(b"plain text that is long enough").is_err());
    }

    #[test]
    fn ignored_keys_do_not_count() {
        for k in [
            "note",
            "source:geometry",
            "name:wikidata",
            "contact:phone",
            "check_date",
        ] {
            assert!(ignored_key(k), "{k}");
        }
        for k in [
            "highway",
            "name",
            "surface",
            "building",
            "landuse",
            "lit",
            "addr:street",
        ] {
            assert!(!ignored_key(k), "{k}");
        }
    }

    #[test]
    fn a_moved_node_changes_the_segments_beside_it_only() {
        let old = [(0.0, 0.0), (0.0, 1.0), (0.0, 2.0), (0.0, 3.0), (0.0, 4.0)];
        let mut new = old;
        new[2] = (0.1, 2.0);
        let g = changed_segment_groups(&old, &new);
        assert_eq!(g.len(), 1, "{g:?}");
        let lons: Vec<f64> = g[0].iter().map(|p| p.1).collect();
        assert!(lons.iter().all(|&l| (1.0..=3.0).contains(&l)), "{lons:?}");
        // Two edits far apart: two groups.
        new[0] = (0.2, 0.0);
        new[4] = (0.2, 4.0);
        new[2] = old[2];
        assert_eq!(changed_segment_groups(&old, &new).len(), 2);
        // Same line, reversed: nothing changed.
        let rev: Vec<_> = old.iter().rev().copied().collect();
        assert!(changed_segment_groups(&old, &rev).is_empty());
    }

    type WayDef<'a> = (i64, Vec<i64>, &'a [(&'a str, &'a str)]);

    fn side(nodes: &[(i64, (f64, f64))], ways: &[WayDef<'_>]) -> Side {
        let mut s = Side::default();
        for &(id, p) in nodes {
            s.nodes.insert(id, p);
        }
        for (id, n, t) in ways {
            let tags = t
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            s.ways.insert(*id, (n.clone(), tags));
        }
        s
    }

    #[test]
    fn changed_objects_carry_their_old_and_new_geometry() {
        let pts = [(1, (48.0, 8.0)), (2, (48.0, 8.01)), (3, (48.0, 8.02))];
        let road: &[(&str, &str)] = &[("highway", "residential")];
        let old = side(&pts, &[(7, vec![1, 2, 3], road)]);
        // Node 2 moved; way 7 itself is not in the change file.
        let mut moved = pts;
        moved[1].1 = (48.001, 8.01);
        let new = side(&moved, &[(7, vec![1, 2, 3], road)]);
        let ids = ChangedIds {
            nodes: BTreeSet::from([2]),
            ..Default::default()
        };
        let (objs, unseen) = changed_objects(&ids, &old, &new);
        assert_eq!(unseen, 0);
        assert_eq!(objs.len(), 2, "{objs:?}");
        assert!(
            !objs[0].roads && objs[1].roads,
            "the road way touches roads"
        );
        assert_eq!(
            (objs[0].kind.as_str(), objs[0].why.as_str()),
            ("node", "moved")
        );
        assert_eq!(
            (objs[1].kind.as_str(), objs[1].why.as_str()),
            ("way", "segments")
        );
        // A tag the builder ignores: unseen.
        let mut noted = side(&pts, &[(7, vec![1, 2, 3], road)]);
        noted.node_tags.insert(2, SeenTags::new());
        let mut before = side(&pts, &[(7, vec![1, 2, 3], road)]);
        before.node_tags.insert(2, SeenTags::new());
        let (objs, unseen) = changed_objects(&ids, &before, &noted);
        assert!(
            objs.iter().all(|o| o.kind != "node") && unseen >= 1,
            "{objs:?}"
        );
        // A way whose class changed: the whole way.
        let track: &[(&str, &str)] = &[("highway", "track")];
        let new = side(&pts, &[(7, vec![1, 2, 3], track)]);
        let ids = ChangedIds {
            ways: BTreeSet::from([7]),
            ..Default::default()
        };
        let (objs, _) = changed_objects(&ids, &old, &new);
        assert_eq!(objs[0].why, "tags");
        assert!(matches!(&objs[0].shapes[0], Shape::Line(l) if l.len() == 3));
        // A closed area deleted: its line and its area.
        let ring: &[(&str, &str)] = &[("landuse", "meadow")];
        let pts4 = [
            (1, (48.0, 8.0)),
            (2, (48.0, 8.01)),
            (3, (48.01, 8.01)),
            (4, (48.01, 8.0)),
        ];
        let old = side(&pts4, &[(8, vec![1, 2, 3, 4, 1], ring)]);
        let ids = ChangedIds {
            ways: BTreeSet::from([8]),
            ..Default::default()
        };
        let (objs, _) = changed_objects(&ids, &old, &Side::default());
        assert_eq!(objs[0].why, "deleted");
        assert!(objs[0].shapes.iter().any(|s| matches!(s, Shape::Area(_))));
        // The JSON round trip.
        let c = Changes {
            format: CHANGES_FORMAT,
            source: "test".into(),
            ids,
            unseen: 0,
            objects: objs,
        };
        assert_eq!(Changes::parse(&c.to_json()).unwrap(), c);
    }

    #[test]
    fn a_relation_whose_member_list_changed_counts_the_changed_members_only() {
        // A bus line along three road ways; one more way added.
        let pts = [
            (1, (48.0, 8.0)),
            (2, (48.0, 8.1)),
            (3, (48.0, 8.2)),
            (4, (48.0, 8.3)),
        ];
        let road: &[(&str, &str)] = &[("highway", "secondary")];
        let ways = [
            (11, vec![1, 2], road),
            (12, vec![2, 3], road),
            (13, vec![3, 4], road),
        ];
        let bus: SeenTags = [("type", "route"), ("route", "bus")]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let member = |id| (1u8, id, String::new());
        let mut old = side(&pts, &ways);
        old.relations
            .insert(5, (vec![member(11), member(12)], bus.clone()));
        let mut new = side(&pts, &ways);
        new.relations
            .insert(5, (vec![member(11), member(12), member(13)], bus));
        let ids = ChangedIds {
            relations: BTreeSet::from([5]),
            ..Default::default()
        };
        let (objs, _) = changed_objects(&ids, &old, &new);
        assert_eq!(objs.len(), 1);
        assert_eq!(objs[0].why, "members");
        assert_eq!(
            objs[0].shapes,
            vec![Shape::Line(vec![(48.0, 8.2), (48.0, 8.3)])],
            "only the added way"
        );
        assert!(!objs[0].roads, "a bus line does not move road heights");
        let water: SeenTags = [("natural".to_string(), "water".to_string())].into();
        assert!(touches_roads(&water));
    }

    #[test]
    fn extracts_compared_and_read_from_pbf() {
        use crate::osm::tests::pbf::{block, file};
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.pbf");
        let new = dir.path().join("new.pbf");
        let nodes = [(1, 48.0, 8.0), (2, 48.0, 8.01), (3, 48.0, 8.02)];
        std::fs::write(&old, file(&[block(&nodes, &[(5, vec![1, 2, 3], false)])])).unwrap();
        let mut moved = nodes;
        moved[2].1 = 48.002;
        std::fs::write(
            &new,
            file(&[block(
                &moved,
                &[(5, vec![1, 2, 3], false), (6, vec![1, 3], true)],
            )]),
        )
        .unwrap();
        let ids = compare_extracts(std::slice::from_ref(&old), std::slice::from_ref(&new)).unwrap();
        assert_eq!(ids.nodes, BTreeSet::from([3]));
        assert_eq!(ids.ways, BTreeSet::from([6]));
        assert_eq!((ids.created, ids.modified, ids.deleted), (1, 1, 0));
        let c = changes(&[old], &[new], &[]).unwrap();
        let kinds: Vec<(&str, i64, &str)> = c
            .objects
            .iter()
            .map(|o| (o.kind.as_str(), o.id, o.why.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [
                ("node", 3, "moved"),
                ("way", 5, "segments"),
                ("way", 6, "created")
            ]
        );
    }
}
