//! What OSM maps between two roads that only touch (spec 4.8.10 part 6,
//! *Roads that only touch*): a traffic or grass island, a kerb, a fence or
//! a wall. The place grouping never merges two such roads across one.
//!
//! Read with the OSM ([`read`], [`keep`]); the grouping takes them in local
//! metres ([`kept`]). Build-only.

use std::collections::{HashMap, HashSet};

/// A line or ring of a [`Sep`] in lat/lon degrees.
pub type SepLine = (Sep, Vec<(f64, f64)>);

type P2 = [f64; 2];

/// Grid cell (m).
const CELL_M: f64 = 16.0;
/// A line this close (m) to the line between the two roads' points lies
/// between them.
const NEAR_M: f64 = 0.3;
/// A kerb node this close (m).
const KERB_NODE_M: f64 = 1.0;
/// A line separates two roads where it runs within this angle of them (a
/// fence ending at a road does not).
const ANGLE_DEG: f64 = 35.0;
/// Points closer than this (m) have nothing between them.
const MIN_APART_M: f64 = 0.5;

/// The kinds of mapped separators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Sep {
    /// `traffic_calming=island`, `area:highway=traffic_island`,
    /// `landuse=grass | flowerbed`.
    Island,
    /// `barrier=kerb` (a way or a node).
    Kerb,
    /// `barrier=fence`.
    Fence,
    /// `barrier=wall | retaining_wall | city_wall`.
    Wall,
}

impl Sep {
    /// The kind of a way's tags, if it is one.
    pub fn of_tags<'a>(mut tags: impl Iterator<Item = (&'a str, &'a str)>) -> Option<Self> {
        tags.find_map(|(k, v)| match (k, v) {
            ("barrier", "kerb") => Some(Sep::Kerb),
            ("barrier", "fence") => Some(Sep::Fence),
            ("barrier", "wall" | "retaining_wall" | "city_wall") => Some(Sep::Wall),
            ("traffic_calming", "island")
            | ("area:highway", "traffic_island")
            | ("landuse", "grass" | "flowerbed") => Some(Sep::Island),
            _ => None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Sep::Island => "island",
            Sep::Kerb => "kerb",
            Sep::Fence => "fence",
            Sep::Wall => "wall",
        }
    }
}

/// The separators in local metres.
#[derive(Debug, Clone, Default)]
pub struct Separators {
    segs: Vec<(Sep, P2, P2)>,
    islands: Vec<Vec<P2>>,
    kerbs: Vec<P2>,
    grid: HashMap<(i64, i64), Vec<u32>>,
    island_grid: HashMap<(i64, i64), Vec<u32>>,
    kerb_grid: HashMap<(i64, i64), Vec<u32>>,
}

fn cell(v: f64) -> i64 {
    (v / CELL_M).floor() as i64
}

fn cells(a: P2, b: P2, m: f64) -> impl Iterator<Item = (i64, i64)> {
    let (x0, x1) = (cell(a[0].min(b[0]) - m), cell(a[0].max(b[0]) + m));
    let (z0, z1) = (cell(a[1].min(b[1]) - m), cell(a[1].max(b[1]) + m));
    (x0..=x1).flat_map(move |x| (z0..=z1).map(move |z| (x, z)))
}

fn sub(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn cross(a: P2, b: P2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn seg_dist(p: P2, a: P2, b: P2) -> f64 {
    let d = sub(b, a);
    let l2 = d[0] * d[0] + d[1] * d[1];
    let t = if l2 < 1e-12 {
        0.0
    } else {
        (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0)
    };
    (p[0] - a[0] - d[0] * t).hypot(p[1] - a[1] - d[1] * t)
}

fn seg_seg(a: P2, b: P2, c: P2, d: P2) -> f64 {
    let (r, s) = (sub(b, a), sub(d, c));
    let den = cross(r, s);
    if den.abs() > 1e-12 {
        let t = cross(sub(c, a), s) / den;
        let u = cross(sub(c, a), r) / den;
        if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
            return 0.0;
        }
    }
    seg_dist(a, c, d)
        .min(seg_dist(b, c, d))
        .min(seg_dist(c, a, b))
        .min(seg_dist(d, a, b))
}

fn inside(poly: &[P2], p: P2) -> bool {
    let mut c = false;
    let n = poly.len();
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            c = !c;
        }
        j = i;
    }
    c
}

impl Separators {
    /// Lines (an island's closed outline is its area too) and kerb nodes,
    /// in local metres.
    pub fn new(lines: impl IntoIterator<Item = (Sep, Vec<P2>)>, kerbs: Vec<P2>) -> Self {
        let mut s = Separators::default();
        for (k, pts) in lines {
            for w in pts.windows(2) {
                let id = s.segs.len() as u32;
                s.segs.push((k, w[0], w[1]));
                for c in cells(w[0], w[1], 0.0) {
                    s.grid.entry(c).or_default().push(id);
                }
            }
            if k == Sep::Island && pts.len() >= 4 && pts.first() == pts.last() {
                let id = s.islands.len() as u32;
                let mut lo = [f64::MAX; 2];
                let mut hi = [f64::MIN; 2];
                for p in &pts {
                    lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                    hi = [hi[0].max(p[0]), hi[1].max(p[1])];
                }
                for c in cells(lo, hi, 0.0) {
                    s.island_grid.entry(c).or_default().push(id);
                }
                s.islands.push(pts);
            }
        }
        for (i, k) in kerbs.iter().enumerate() {
            s.kerb_grid
                .entry((cell(k[0]), cell(k[1])))
                .or_default()
                .push(i as u32);
        }
        s.kerbs = kerbs;
        s
    }

    pub fn len(&self) -> usize {
        self.segs.len() + self.kerbs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// What lies between the points `pa` and `pb` of two roads running in
    /// direction `dir` there: a line along them crossing the way between, an
    /// island area holding the middle (and neither road), a kerb node.
    pub fn between(&self, pa: P2, pb: P2, dir: P2) -> Option<Sep> {
        if (pa[0] - pb[0]).hypot(pa[1] - pb[1]) < MIN_APART_M {
            return None;
        }
        let cos = ANGLE_DEG.to_radians().cos();
        let mut found: Option<Sep> = None;
        let mut take = |k: Sep| found = Some(found.map_or(k, |f| f.min(k)));
        for c in cells(pa, pb, NEAR_M) {
            for &id in self.grid.get(&c).into_iter().flatten() {
                let (k, a, b) = self.segs[id as usize];
                let ab = sub(b, a);
                let l = ab[0].hypot(ab[1]);
                if l < 1e-6 || (ab[0] * dir[0] + ab[1] * dir[1]).abs() / l < cos {
                    continue;
                }
                if seg_seg(pa, pb, a, b) <= NEAR_M {
                    take(k);
                }
            }
        }
        let mid = [(pa[0] + pb[0]) / 2.0, (pa[1] + pb[1]) / 2.0];
        let cell_of_mid = (cell(mid[0]), cell(mid[1]));
        for &id in self.island_grid.get(&cell_of_mid).into_iter().flatten() {
            let ring = &self.islands[id as usize];
            if inside(ring, mid) && !inside(ring, pa) && !inside(ring, pb) {
                take(Sep::Island);
            }
        }
        for c in cells(pa, pb, KERB_NODE_M) {
            for &id in self.kerb_grid.get(&c).into_iter().flatten() {
                if seg_dist(self.kerbs[id as usize], pa, pb) <= KERB_NODE_M {
                    take(Sep::Kerb);
                }
            }
        }
        found
    }
}

/// The separators of an extract in lat/lon.
#[derive(Debug, Clone, Default)]
pub struct OsmSeparators {
    pub lines: Vec<SepLine>,
    /// `barrier=kerb` nodes.
    pub kerbs: Vec<(f64, f64)>,
}

impl OsmSeparators {
    /// In local metres.
    pub fn project(&self, project: impl Fn(f64, f64) -> P2) -> Separators {
        Separators::new(
            self.lines
                .iter()
                .map(|(k, pts)| (*k, pts.iter().map(|&(la, lo)| project(la, lo)).collect())),
            self.kerbs.iter().map(|&(la, lo)| project(la, lo)).collect(),
        )
    }
}

/// The separators of an extract with a point inside `bounds` (south, west,
/// north, east).
pub fn read(
    path: &std::path::Path,
    bounds: (f64, f64, f64, f64),
) -> Result<OsmSeparators, crate::osm::OsmError> {
    use crate::osm::par_elements;
    let ways = par_elements(path, |el, out| {
        if let osmpbf::Element::Way(w) = el
            && let Some(k) = Sep::of_tags(w.tags())
        {
            out.push((k, w.refs().collect::<Vec<i64>>()));
        }
    })?;
    let needed: HashSet<i64> = ways.iter().flat_map(|l| l.1.iter().copied()).collect();
    let (s, w, n, e) = bounds;
    let inb = |la: f64, lo: f64| la >= s && la <= n && lo >= w && lo <= e;
    fn kerb<'a>(mut tags: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
        tags.any(|(k, v)| k == "barrier" && v == "kerb")
    }
    enum N {
        Pos(i64, (f64, f64)),
        Kerb((f64, f64)),
    }
    let found = par_elements(path, |el, out| {
        let (id, la, lo, k) = match el {
            osmpbf::Element::Node(nd) => (nd.id(), nd.lat(), nd.lon(), kerb(nd.tags())),
            osmpbf::Element::DenseNode(nd) => (nd.id(), nd.lat(), nd.lon(), kerb(nd.tags())),
            _ => return,
        };
        if k && inb(la, lo) {
            out.push(N::Kerb((la, lo)));
        }
        if needed.contains(&id) {
            out.push(N::Pos(id, (la, lo)));
        }
    })?;
    let mut out = OsmSeparators::default();
    let mut nodes: HashMap<i64, (f64, f64)> = HashMap::new();
    for x in found {
        match x {
            N::Pos(id, p) => {
                nodes.insert(id, p);
            }
            N::Kerb(p) => out.kerbs.push(p),
        }
    }
    for (k, refs) in ways {
        let pts: Vec<(f64, f64)> = refs.iter().filter_map(|r| nodes.get(r).copied()).collect();
        if pts.len() >= 2 && pts.iter().any(|&(la, lo)| inb(la, lo)) {
            out.lines.push((k, pts));
        }
    }
    Ok(out)
}

static KEPT: std::sync::RwLock<Option<OsmSeparators>> = std::sync::RwLock::new(None);

/// The separators the build's grouping uses from now on (read with the
/// OSM).
pub fn keep(s: OsmSeparators) {
    if let Ok(mut k) = KEPT.write() {
        *k = Some(s);
    }
}

/// The kept separators in local metres (none read: none).
pub fn kept(project: impl Fn(f64, f64) -> P2) -> Separators {
    KEPT.read()
        .ok()
        .and_then(|k| k.as_ref().map(|s| s.project(project)))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALONG_X: P2 = [1.0, 0.0];

    #[test]
    fn the_mapped_kinds() {
        let of = |k: &'static str, v: &'static str| Sep::of_tags([(k, v)].into_iter());
        assert_eq!(of("barrier", "kerb"), Some(Sep::Kerb));
        assert_eq!(of("barrier", "fence"), Some(Sep::Fence));
        assert_eq!(of("barrier", "retaining_wall"), Some(Sep::Wall));
        assert_eq!(of("traffic_calming", "island"), Some(Sep::Island));
        assert_eq!(of("area:highway", "traffic_island"), Some(Sep::Island));
        assert_eq!(of("landuse", "grass"), Some(Sep::Island));
        assert_eq!(of("area:highway", "primary"), None, "a road's own area");
        assert_eq!(of("highway", "primary"), None);
    }

    #[test]
    fn a_line_along_the_roads_separates_one_ending_at_them_does_not() {
        let s = Separators::new([(Sep::Fence, vec![[0.0, 2.5], [50.0, 2.5]])], Vec::new());
        assert_eq!(
            s.between([20.0, 0.0], [20.0, 5.0], ALONG_X),
            Some(Sep::Fence)
        );
        assert_eq!(s.between([60.0, 0.0], [60.0, 5.0], ALONG_X), None);
        // The same line across roads running along z.
        assert_eq!(s.between([20.0, 0.0], [20.0, 5.0], [0.0, 1.0]), None);
    }

    #[test]
    fn an_island_area_between_and_a_kerb_node_separate() {
        let ring = vec![[0.0, 1.0], [50.0, 1.0], [50.0, 4.0], [0.0, 4.0], [0.0, 1.0]];
        let s = Separators::new([(Sep::Island, ring)], vec![[100.0, 2.5]]);
        assert_eq!(
            s.between([20.0, 0.0], [20.0, 5.0], ALONG_X),
            Some(Sep::Island)
        );
        assert_eq!(
            s.between([100.0, 0.0], [100.0, 5.0], ALONG_X),
            Some(Sep::Kerb)
        );
        // A meadow holding both roads is not between them.
        let meadow = vec![
            [0.0, -20.0],
            [50.0, -20.0],
            [50.0, 20.0],
            [0.0, 20.0],
            [0.0, -20.0],
        ];
        let s = Separators::new([(Sep::Island, meadow)], Vec::new());
        assert_eq!(s.between([20.0, 0.0], [20.0, 5.0], ALONG_X), None);
    }
}
