//! Surfaces with fewer triangles, for drawing them from afar (spec 4.5
//! *Roads by distance*): lines and triangle meshes over the ground that keep
//! only the points a tolerance needs.
//!
//! The junction surfaces and places of a town follow the ground with
//! triangles of about a metre; from half a kilometre away their outline and
//! a few heights are all there is to see. [`simplify_surface`] keeps the
//! outline within a distance, then adds inner points where the heights need
//! them (greedy insertion into a constrained Delaunay triangulation). Points
//! are only ever chosen from the given ones, never moved: everything a
//! vertex carries stays right.

use std::collections::{HashMap, HashSet};

use spade::{ConstrainedDelaunayTriangulation, Point2, PositionInTriangulation, Triangulation};

/// How far `q` leaves the straight line from `a` to `b` (x, y up, z), over
/// the tolerances across (in the plane) and in height: more than 1 is too
/// far.
pub fn off_line(q: [f32; 3], a: [f32; 3], b: [f32; 3], across: f32, height: f32) -> f32 {
    let d = [b[0] - a[0], b[2] - a[2]];
    let l2 = d[0] * d[0] + d[1] * d[1];
    let t = if l2 > 1e-9 {
        (((q[0] - a[0]) * d[0] + (q[2] - a[2]) * d[1]) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let e = [0, 1, 2].map(|k| q[k] - (a[k] + (b[k] - a[k]) * t));
    (e[0].hypot(e[2]) / across).max(e[1].abs() / height)
}

/// The points of `0..n` kept so that `off(a, b, i)` – how far point `i`
/// leaves the straight piece from `a` to `b`, over its tolerance – is at
/// most 1 everywhere and `must_split(a, b)` holds for no piece that can be
/// cut (Douglas–Peucker over any number of lines at once): ascending, the
/// first and the last always.
pub fn keep_along(
    n: usize,
    off: impl Fn(usize, usize, usize) -> f32,
    must_split: impl Fn(usize, usize) -> bool,
) -> Vec<usize> {
    if n <= 2 {
        return (0..n).collect();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0usize, n - 1)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (mut worst, mut at) = (0.0f32, a);
        for i in a + 1..b {
            let e = off(a, b, i);
            if e > worst {
                (worst, at) = (e, i);
            }
        }
        if worst > 1.0 || must_split(a, b) {
            let m = if worst > 1.0 { at } else { a.midpoint(b) };
            keep[m] = true;
            stack.push((a, m));
            stack.push((m, b));
        }
    }
    (0..n).filter(|&i| keep[i]).collect()
}

/// A triangle no higher than this is a sliver (m): points moved onto one
/// another by a centimetre may have turned it over.
const SLIVER_M: f32 = 0.02;

/// `tris` without those that have a corner twice, and with the slivers
/// (their winding says nothing) turned to go along with their neighbours.
fn clean(points: &[[f32; 3]], tris: &[[u32; 3]]) -> Vec<[u32; 3]> {
    let flat = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| points[i as usize]);
        let long = |a: [f32; 3], b: [f32; 3]| (b[0] - a[0]).hypot(b[2] - a[2]);
        let twice = (b[0] - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (b[2] - a[2]);
        twice.abs() < SLIVER_M * long(a, b).max(long(b, c)).max(long(c, a))
    };
    let edges = |t: [u32; 3]| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])];
    let (mut slivers, mut out): (Vec<_>, Vec<_>) = tris
        .iter()
        .copied()
        .filter(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0])
        .partition(flat);
    // Only the edges a sliver has matter, either way round.
    let asked: HashSet<(u32, u32)> = slivers
        .iter()
        .flat_map(|t| edges(*t))
        .flat_map(|(a, b)| [(a, b), (b, a)])
        .collect();
    let mut used: HashSet<(u32, u32)> = match slivers.is_empty() {
        true => HashSet::new(),
        false => out
            .iter()
            .flat_map(|t| edges(*t))
            .filter(|e| asked.contains(e))
            .collect(),
    };
    // From the triangles with an area inwards through strings of slivers.
    while !slivers.is_empty() {
        let before = slivers.len();
        slivers.retain(|&t| {
            let turned = [t[0], t[2], t[1]];
            let meets = |t: [u32; 3]| edges(t).iter().any(|&(a, b)| used.contains(&(b, a)));
            let t = match (meets(t), meets(turned)) {
                (true, _) => t,
                (_, true) => turned,
                _ => return true,
            };
            used.extend(edges(t));
            out.push(t);
            false
        });
        if slivers.len() == before {
            // Nothing beside them: nothing to see.
            break;
        }
    }
    out
}

/// The boundary of `tris` as chains of points, each between two points that
/// must stay (`pinned`, or where the boundary touches itself); closed rings
/// without such points are cut in two at far ends. `None` if two triangles
/// run along an edge the same way (not a surface).
fn chains(
    points: &[[f32; 3]],
    tris: &[[u32; 3]],
    pinned: &dyn Fn(u32) -> bool,
) -> Option<Vec<Vec<u32>>> {
    let mut edges: Vec<(u32, u32)> = Vec::with_capacity(3 * tris.len());
    for t in tris {
        edges.extend((0..3).map(|k| (t[k], t[(k + 1) % 3])));
    }
    edges.sort_unstable();
    if edges.windows(2).any(|e| e[0] == e[1]) {
        return None;
    }
    let mut next: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut starts = Vec::new();
    // In the triangles' order, so the result never depends on the hashing.
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if edges.binary_search(&(b, a)).is_err() {
                next.entry(a).or_default().push(b);
                starts.push(a);
            }
        }
    }
    drop(edges);
    let pins: Vec<u32> = {
        let mut p: Vec<u32> = starts
            .iter()
            .copied()
            .filter(|&a| pinned(a) || next[&a].len() > 1)
            .collect();
        p.sort_unstable();
        p.dedup();
        p
    };
    let stop = |a: u32| pins.binary_search(&a).is_ok();
    let mut out = Vec::new();
    for from in pins.iter().chain(&starts) {
        while let Some(b) = next.get_mut(from).and_then(Vec::pop) {
            let mut c = vec![*from, b];
            let mut at = b;
            while at != *from && !stop(at) {
                at = next.get_mut(&at).and_then(Vec::pop)?;
                c.push(at);
            }
            if c[0] != at {
                out.push(c);
                continue;
            }
            // A ring: cut where it is farthest from its start.
            let far = |o: u32| {
                let p = |i: u32| points[i as usize];
                (1..c.len() - 1)
                    .max_by(|&i, &k| {
                        let d = |i: usize| {
                            let (q, o) = (p(c[i]), p(o));
                            (q[0] - o[0]).hypot(q[2] - o[2])
                        };
                        d(i).total_cmp(&d(k))
                    })
                    .unwrap_or(0)
            };
            let mut ring = c.clone();
            if !stop(*from) {
                // Any point may be its start: one far out is a corner.
                let s = far(*from);
                ring = c[s..c.len() - 1].iter().chain(&c[..=s]).copied().collect();
            }
            let o = points[ring[0] as usize];
            let cut = (1..ring.len() - 1)
                .max_by(|&i, &k| {
                    let d = |i: usize| {
                        let q = points[ring[i] as usize];
                        (q[0] - o[0]).hypot(q[2] - o[2])
                    };
                    d(i).total_cmp(&d(k))
                })
                .unwrap_or(1);
            out.push(ring[..=cut].to_vec());
            out.push(ring[cut..].to_vec());
        }
    }
    Some(out)
}

/// `tris` over `points` (x, y up, z; triangles that share an edge share its
/// two indices and are wound alike) with fewer triangles: the outline within
/// `across` (m) of the given one, every height within `height` (m); the
/// `pinned` points of the outline stay. The result uses a part of the given
/// points and is wound as the input. `None` where the input is not one
/// layer of surface or its simplified outline would cross itself: draw it as
/// it is.
pub fn simplify_surface(
    points: &[[f32; 3]],
    tris: &[[u32; 3]],
    pinned: &dyn Fn(u32) -> bool,
    across: f32,
    height: f32,
) -> Option<Vec<[u32; 3]>> {
    let tris = &clean(points, tris)[..];
    let p = |i: u32| points[i as usize];
    let cross = |a: [f32; 3], b: [f32; 3]| {
        f64::from(a[0]) * f64::from(b[2]) - f64::from(b[0]) * f64::from(a[2])
    };
    // The outline's kept edges.
    let mut outline: Vec<(u32, u32)> = Vec::new();
    for c in chains(points, tris, pinned)? {
        let off =
            |a: usize, b: usize, i: usize| off_line(p(c[i]), p(c[a]), p(c[b]), across, height);
        let k = keep_along(c.len(), off, |_, _| false);
        outline.extend(k.windows(2).map(|w| (c[w[0]], c[w[1]])));
    }
    let area: f64 = 0.5 * outline.iter().map(|&(a, b)| cross(p(a), p(b))).sum::<f64>();
    if area.abs() < 1e-3 {
        // Thinner than the tolerance: nothing to see.
        return Some(Vec::new());
    }
    // Triangulated, each vertex with its point.
    let mut cdt: ConstrainedDelaunayTriangulation<Point2<f64>> = Default::default();
    let mut orig: Vec<u32> = Vec::new();
    let put = |cdt: &mut ConstrainedDelaunayTriangulation<Point2<f64>>, orig: &mut Vec<u32>, i| {
        let q = p(i);
        let h = cdt
            .insert(Point2::new(f64::from(q[0]), f64::from(q[2])))
            .ok()?;
        if h.index() == orig.len() {
            orig.push(i);
        }
        // Two points over one another: two layers.
        (orig[h.index()] == i).then_some(h)
    };
    let mut handle = HashMap::new();
    for i in outline.iter().flat_map(|e| [e.0, e.1]) {
        if let std::collections::hash_map::Entry::Vacant(e) = handle.entry(i) {
            e.insert(put(&mut cdt, &mut orig, i)?);
        }
    }
    for (a, b) in &outline {
        let (a, b) = (handle[a], handle[b]);
        if !cdt.can_add_constraint(a, b) {
            return None;
        }
        cdt.add_constraint(a, b);
    }
    let inside = |q: [f64; 2]| {
        outline.iter().fold(false, |s, &(a, b)| {
            let (a, b) = (p(a), p(b));
            let (a, b) = ([a[0], a[2]].map(f64::from), [b[0], b[2]].map(f64::from));
            s ^ ((a[1] > q[1]) != (b[1] > q[1])
                && q[0] < (b[0] - a[0]) * (q[1] - a[1]) / (b[1] - a[1]) + a[0])
        })
    };
    // Inner points where the heights need them, the worst of each triangle
    // per round.
    let mut inner: Vec<u32> = tris.iter().flatten().copied().collect();
    inner.sort_unstable();
    inner.dedup();
    inner.retain(|i| !handle.contains_key(i));
    for _ in 0..16 {
        let mut worst: HashMap<usize, (f64, u32)> = HashMap::new();
        for &i in &inner {
            let q = p(i);
            let (x, z) = (f64::from(q[0]), f64::from(q[2]));
            let f = match cdt.locate(Point2::new(x, z)) {
                PositionInTriangulation::OnFace(f) => cdt.face(f),
                PositionInTriangulation::OnEdge(e) => {
                    let e = cdt.directed_edge(e);
                    // An edge of the outline is within its tolerance.
                    if cdt.is_constraint_edge(e.as_undirected().fix()) {
                        continue;
                    }
                    let Some(f) = e.face().as_inner().or_else(|| e.rev().face().as_inner()) else {
                        continue;
                    };
                    f
                }
                _ => continue,
            };
            let v = f.vertices().map(|v| orig[v.fix().index()]).map(p);
            let v = v.map(|q| q.map(f64::from));
            let d = |a: [f64; 3], b: [f64; 3]| (a[0] - x) * (b[2] - z) - (b[0] - x) * (a[2] - z);
            let w = [d(v[1], v[2]), d(v[2], v[0]), d(v[0], v[1])];
            let y = (0..3).map(|k| w[k] * v[k][1]).sum::<f64>() / (w[0] + w[1] + w[2]);
            let e = (y - f64::from(q[1])).abs() / f64::from(height);
            if e > 1.0 && worst.get(&f.index()).is_none_or(|o| e > o.0) {
                worst.insert(f.index(), (e, i));
            }
        }
        // Points beyond the simplified outline are none of its heights.
        let mut add: Vec<u32> = worst
            .into_values()
            .map(|(_, i)| i)
            .filter(|&i| inside([p(i)[0], p(i)[2]].map(f64::from)))
            .collect();
        if add.is_empty() {
            break;
        }
        add.sort_unstable();
        for i in add {
            put(&mut cdt, &mut orig, i)?;
        }
    }
    let mut out = Vec::new();
    let mut got = 0.0;
    for f in cdt.inner_faces() {
        let v = f.vertices().map(|v| orig[v.fix().index()]);
        let c = v.map(p).iter().fold([0.0; 2], |s, q| {
            [s[0] + f64::from(q[0]) / 3.0, s[1] + f64::from(q[2]) / 3.0]
        });
        if !inside(c) {
            continue;
        }
        got += 0.5 * (cross(p(v[0]), p(v[1])) + cross(p(v[1]), p(v[2])) + cross(p(v[2]), p(v[0])));
        out.push(if area > 0.0 { v } else { [v[0], v[2], v[1]] });
    }
    ((got - area.abs()).abs() <= 0.02 + 1e-3 * area.abs()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid of `n` × `m` metre squares with heights `y`, without the
    /// squares `hole` names.
    fn grid(
        n: u32,
        m: u32,
        y: impl Fn(f32, f32) -> f32,
        hole: impl Fn(u32, u32) -> bool,
    ) -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
        let pts = (0..=m)
            .flat_map(|j| (0..=n).map(move |i| (i as f32, j as f32)))
            .map(|(x, z)| [x, y(x, z), z])
            .collect();
        let mut t = Vec::new();
        for j in 0..m {
            for i in 0..n {
                if hole(i, j) {
                    continue;
                }
                let a = j * (n + 1) + i;
                t.push([a, a + n + 1, a + 1]);
                t.push([a + 1, a + n + 1, a + n + 2]);
            }
        }
        (pts, t)
    }

    fn area(p: &[[f32; 3]], t: &[[u32; 3]]) -> f32 {
        t.iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| p[i as usize]);
                0.5 * ((b[0] - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (b[2] - a[2]))
            })
            .sum()
    }

    fn height(p: &[[f32; 3]], t: &[[u32; 3]], x: f32, z: f32) -> Option<f32> {
        t.iter().find_map(|t| {
            let [a, b, c] = t.map(|i| p[i as usize]);
            let d = |a: [f32; 3], b: [f32; 3]| (a[0] - x) * (b[2] - z) - (b[0] - x) * (a[2] - z);
            let w = [d(b, c), d(c, a), d(a, b)];
            let s: f32 = w.iter().sum();
            (s.abs() > 1e-9 && w.iter().all(|w| w / s >= -1e-4))
                .then(|| (w[0] * a[1] + w[1] * b[1] + w[2] * c[1]) / s)
        })
    }

    /// A flat rectangle is two triangles, wound as before; a hole stays one.
    #[test]
    fn a_plane_needs_its_outline_only() {
        let (p, t) = grid(20, 10, |x, z| 0.1 * x + 0.2 * z, |_, _| false);
        let s = simplify_surface(&p, &t, &|_| false, 0.3, 0.1).unwrap();
        assert_eq!(s.len(), 2, "{s:?}");
        assert!((area(&p, &s) - area(&p, &t)).abs() < 1e-3);
        let hole = |i, j| (8..12).contains(&i) && (4..7).contains(&j);
        let (p, t) = grid(20, 10, |_, _| 3.0, hole);
        let s = simplify_surface(&p, &t, &|_| false, 0.3, 0.1).unwrap();
        assert_eq!(s.len(), 8);
        assert!((area(&p, &s) - area(&p, &t)).abs() < 1e-3);
        assert!(height(&p, &s, 10.0, 5.5).is_none());
    }

    /// A hill keeps the points its heights need: every point within the
    /// tolerance of the result, with a part of the triangles.
    #[test]
    fn heights_stay_within_the_tolerance() {
        let y = |x: f32, z: f32| 2.0 * (x * 0.2).sin() * (z * 0.15).cos();
        let (p, t) = grid(40, 40, y, |_, _| false);
        let s = simplify_surface(&p, &t, &|_| false, 0.3, 0.12).unwrap();
        assert!(s.len() * 4 < t.len(), "{} of {}", s.len(), t.len());
        for q in &p {
            let h = height(&p, &s, q[0], q[2]).expect("covered");
            assert!((h - q[1]).abs() <= 0.13, "{q:?}: {h}");
        }
    }

    /// A pinned outline point stays, though it lies on a straight line.
    #[test]
    fn pinned_points_stay() {
        let (p, t) = grid(20, 10, |_, _| 0.0, |_, _| false);
        let s = simplify_surface(&p, &t, &|i| i == 7, 0.3, 0.1).unwrap();
        assert!(s.iter().flatten().any(|&i| i == 7));
        assert_eq!(s.len(), 3);
    }

    /// Two squares touching at a corner stay two; a surface folded over
    /// itself is refused, not drawn wrong.
    #[test]
    fn touching_corners_and_folds() {
        let (p, t) = grid(20, 20, |_, _| 0.0, |i, j| (i < 10) != (j < 10));
        let s = simplify_surface(&p, &t, &|_| false, 0.3, 0.1).unwrap();
        assert_eq!(s.len(), 4);
        assert!((area(&p, &s) - area(&p, &t)).abs() < 1e-3);
        let mut twice = t.clone();
        twice.push(t[0]);
        assert!(simplify_surface(&p, &twice, &|_| false, 0.3, 0.1).is_none());
        assert_eq!(
            simplify_surface(&p, &[], &|_| false, 0.3, 0.1),
            Some(vec![])
        );
    }

    /// A sliver between a long edge and the point on it, turned over by
    /// rounding, does not make the surface unreadable.
    #[test]
    fn a_sliver_turned_over_is_no_fold() {
        let p = [[0.0, 0.0], [2.0, 0.0], [1.0, 0.0], [1.0, 2.0], [1.0, -2.0]]
            .map(|q| [q[0], 0.0, q[1]]);
        for sliver in [[0, 1, 2], [0, 2, 1]] {
            let t = [[0, 3, 1], [4, 0, 2], [4, 2, 1], sliver];
            let s = simplify_surface(&p, &t, &|_| false, 0.3, 0.1).expect("a surface");
            assert_eq!(s.len(), 2, "{s:?}");
            assert!((area(&p, &s) - area(&p, &t[..3])).abs() < 1e-3);
        }
    }
}
