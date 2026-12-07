//! The outline of a union of carriageways (spec 4.8.10 W2b): the boundary
//! of several roads' bands and the discs round their vertices, as any
//! simple polygon with holes – for the road surface plan's larger clusters
//! (a roundabout's ring and its splitter islands as one surface, its
//! central island a hole), forks whose arms lie on each other for tens of
//! metres and junctions whose mouths interleave round the vertex, where
//! W2's outline (ordered by the polar angle round the vertex) cannot hold
//! them.
//!
//! Every band is a road's centre line offset by its half width on both
//! sides (mitred at its points; a road that curves tighter than its half
//! width fails); an arm's band ends at its **mouth row**, which stays whole
//! on the outline (tagged with its arm). Each vertex of the surface gets a
//! disc a little wider than its widest road, so the bands' square ends
//! there lie inside it. The union's boundary is found on the arrangement
//! of all pieces: every piece split where it crosses another, kept where
//! its middle lies outside every other polygon, the kept pieces chained
//! with the interior on their left (the rightmost turn where several
//! meet). The outer loop runs counter-clockwise; holes (clockwise) of less
//! than [`HOLE_MIN_M2`] are paved over (a sliver between three bands is no
//! island). Pure and deterministic: pieces in a fixed order, no hashing of
//! floats beyond a 1 µm grid for matching shared points.

use std::collections::HashMap;

use super::{P2, add, cross, dot, mul, norm, sub, unit};

/// A hole of the union smaller than this (m²) is paved over.
pub const HOLE_MIN_M2: f64 = 4.0;
/// A hole narrower than this (m; twice the largest circle inside it) is
/// paved over and drawn as a painted island (spec 4.8.10 R11, W2c (2)).
pub const ISLAND_MIN_WIDTH_M: f64 = 1.0;
/// The side pieces of a band are at most this long (m).
const SIDE_STEP_M: f64 = 1.5;
/// The mouth rows are cut into pieces at most this long (m).
const MOUTH_STEP_M: f64 = super::MOUTH_STEP_M;
/// A vertex's disc reaches this much beyond its widest road (m).
pub const DISC_MARGIN_M: f64 = 0.05;

/// One road's band: its centre line (from its vertex out) and half width;
/// `mouth`: the arm whose mouth row is the band's far end (none for an
/// edge inside the surface).
#[derive(Debug, Clone)]
pub struct Band {
    pub line: Vec<P2>,
    pub half: f64,
    pub mouth: Option<usize>,
}

/// The union's boundary: the outer loop (counter-clockwise) with each
/// point's mouth (the arm whose mouth row it lies on, corners included),
/// and the holes (each counter-clockwise too, as `plane_mesh` takes them;
/// the region inside a hole is not part of the surface).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Loops {
    pub outer: Vec<(P2, Option<usize>)>,
    pub holes: Vec<Vec<P2>>,
    /// Holes narrower than [`ISLAND_MIN_WIDTH_M`]: paved over, drawn as
    /// painted islands (counter-clockwise, as the holes).
    pub painted: Vec<Vec<P2>>,
}

/// The width of a closed loop: twice the radius of the largest circle
/// inside it (m), found on a grid of 2 cm – 5 cm.
pub fn loop_width(p: &[P2]) -> f64 {
    let n = p.len();
    if n < 3 {
        return 0.0;
    }
    let perimeter: f64 = (0..n).map(|k| norm(sub(p[(k + 1) % n], p[k]))).sum();
    // The largest circle's radius is at most 2 A / P: a loop clearly wide
    // enough is not searched.
    let bound = 2.0 * signed_area(p).abs() / perimeter.max(1e-9);
    if bound >= 4.0 * ISLAND_MIN_WIDTH_M {
        return 2.0 * bound;
    }
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for q in p {
        lo = [lo[0].min(q[0]), lo[1].min(q[1])];
        hi = [hi[0].max(q[0]), hi[1].max(q[1])];
    }
    let area = (hi[0] - lo[0]) * (hi[1] - lo[1]);
    let step = (area / 250_000.0).sqrt().clamp(0.02, 0.05);
    let poly = Poly::new(p.to_vec(), vec![None; n]);
    let mut best = 0.0f64;
    let mut y = lo[1] + 0.5 * step;
    while y < hi[1] {
        let mut x = lo[0] + 0.5 * step;
        while x < hi[0] {
            let q = [x, y];
            if poly.contains(q) == Some(true) {
                let d = (0..n)
                    .map(|k| super::seg_dist(q, p[k], p[(k + 1) % n]))
                    .fold(f64::INFINITY, f64::min);
                best = best.max(d);
            }
            x += step;
        }
        y += step;
    }
    2.0 * best
}

/// A closed polygon with a tag per piece (piece k runs from point k to
/// point k + 1).
struct Poly {
    pts: Vec<P2>,
    tags: Vec<Option<usize>>,
    lo: P2,
    hi: P2,
}

impl Poly {
    fn new(pts: Vec<P2>, tags: Vec<Option<usize>>) -> Self {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for q in &pts {
            lo = [lo[0].min(q[0]), lo[1].min(q[1])];
            hi = [hi[0].max(q[0]), hi[1].max(q[1])];
        }
        Self { pts, tags, lo, hi }
    }

    /// Whether `q` lies inside (even-odd); `Some(true)` inside, `None`
    /// within 1 µm of its boundary.
    fn contains(&self, q: P2) -> Option<bool> {
        if q[0] < self.lo[0] - 1e-6
            || q[1] < self.lo[1] - 1e-6
            || q[0] > self.hi[0] + 1e-6
            || q[1] > self.hi[1] + 1e-6
        {
            return Some(false);
        }
        let n = self.pts.len();
        let mut c = false;
        let mut j = n - 1;
        for i in 0..n {
            let (a, b) = (self.pts[i], self.pts[j]);
            if super::seg_dist(q, a, b) < 1e-6 {
                return None;
            }
            if (a[1] > q[1]) != (b[1] > q[1])
                && q[0] < (b[0] - a[0]) * (q[1] - a[1]) / (b[1] - a[1]) + a[0]
            {
                c = !c;
            }
            j = i;
        }
        Some(c)
    }
}

fn signed_area(p: &[P2]) -> f64 {
    let n = p.len();
    let mut a = 0.0;
    for k in 0..n {
        a += cross(p[k], p[(k + 1) % n]);
    }
    0.5 * a
}

/// The points of a straight piece from `a` to `b` cut every `step` (`a`
/// included, `b` not).
fn cut(a: P2, b: P2, step: f64, out: &mut Vec<P2>) {
    let k = (norm(sub(b, a)) / step).ceil().max(1.0) as usize;
    for i in 0..k {
        out.push(add(a, mul(sub(b, a), i as f64 / k as f64)));
    }
}

/// The closed outline of a band (counter-clockwise), its mouth row tagged.
fn band_poly(b: &Band) -> Result<Poly, &'static str> {
    // The centre line without points closer than 1 cm.
    let mut c: Vec<P2> = Vec::with_capacity(b.line.len());
    for &q in &b.line {
        if c.last().is_none_or(|l| norm(sub(q, *l)) > 0.01) {
            c.push(q);
        }
    }
    if c.len() < 2 {
        return Err("a road too short for its band");
    }
    let n = c.len();
    let left = |d: P2| [-d[1], d[0]];
    let dirs: Vec<P2> = c.windows(2).map(|w| unit(sub(w[1], w[0]))).collect();
    let mut l = Vec::with_capacity(n);
    let mut r = Vec::with_capacity(n);
    for k in 0..n {
        let off = if k == 0 {
            mul(left(dirs[0]), b.half)
        } else if k == n - 1 {
            mul(left(dirs[n - 2]), b.half)
        } else {
            let (n1, n2) = (left(dirs[k - 1]), left(dirs[k]));
            let m = unit(add(n1, n2));
            let c1 = dot(m, n1);
            if c1 < 0.25 {
                return Err("a road bends too sharply for its band");
            }
            // The mitre at most twice the half width (a bend over 120°
            // in one step: its outer corner cut).
            mul(m, b.half / c1.max(0.5))
        };
        l.push(add(c[k], off));
        r.push(sub(c[k], off));
    }
    // Left line out, the far end, the right line back, the near end.
    let mut pts = Vec::new();
    let mut tags = Vec::new();
    for k in 0..n - 1 {
        let s = pts.len();
        cut(l[k], l[k + 1], SIDE_STEP_M, &mut pts);
        tags.extend(std::iter::repeat_n(None, pts.len() - s));
    }
    let s = pts.len();
    cut(l[n - 1], r[n - 1], MOUTH_STEP_M, &mut pts);
    tags.extend(std::iter::repeat_n(b.mouth, pts.len() - s));
    for k in (1..n).rev() {
        let s = pts.len();
        cut(r[k], r[k - 1], SIDE_STEP_M, &mut pts);
        tags.extend(std::iter::repeat_n(None, pts.len() - s));
    }
    let s = pts.len();
    cut(r[0], l[0], SIDE_STEP_M, &mut pts);
    tags.extend(std::iter::repeat_n(None, pts.len() - s));
    // A road curving tighter than its half width: its inner side crosses
    // itself – the loop it turns there is cut off at the crossing (the
    // band's inner edge pinches to a point, as the carriageway does).
    untangle(&mut pts, &mut tags)?;
    if signed_area(&pts) < 0.0 {
        // Mirror the order: piece k (k → k+1) becomes piece (n−2−k).
        pts.reverse();
        let m = tags.len();
        let mut t2 = vec![None; m];
        for (k, t) in tags.iter().enumerate() {
            // Old piece k runs from old point k to k+1; reversed, from new
            // point (m−1−(k+1)) mod m to (m−1−k).
            let j = (2 * m - 2 - k) % m;
            t2[j] = *t;
        }
        tags = t2;
    }
    Ok(Poly::new(pts, tags))
}

/// Cuts the loops off a closed outline that crosses itself (pieces k → k+1
/// with their tags): at each crossing of two pieces the side with fewer
/// points goes – unless it holds the mouth row, then the other.
fn untangle(pts: &mut Vec<P2>, tags: &mut Vec<Option<usize>>) -> Result<(), &'static str> {
    for _ in 0..UNTANGLE_MAX {
        let n = pts.len();
        let mut hit = None;
        'find: for i in 0..n {
            for j in i + 2..n {
                if i == 0 && j == n - 1 {
                    continue;
                }
                let (a0, a1, b0, b1) = (pts[i], pts[(i + 1) % n], pts[j], pts[(j + 1) % n]);
                if let Some((t, _)) = crossing(a0, a1, b0, b1) {
                    hit = Some((i, j, add(a0, mul(sub(a1, a0), t))));
                    break 'find;
                }
            }
        }
        let Some((i, j, x)) = hit else {
            return if n >= 3 {
                Ok(())
            } else {
                Err("a road curves tighter than its half width")
            };
        };
        // Inner: points i+1 ..= j (pieces i+1 .. j−1 and the halves of i
        // and j); outer: the rest.
        let inner_mouth = (i + 1..j).any(|k| tags[k].is_some());
        let outer_mouth = (j + 1..n).chain(0..i).any(|k| tags[k].is_some());
        let drop_inner = if inner_mouth == outer_mouth {
            j - i <= n - (j - i)
        } else {
            !inner_mouth
        };
        if drop_inner {
            // … i, X, j+1 …: piece i ends at X, piece X → j+1 is j's.
            let tj = tags[j];
            pts.splice(i + 1..=j, [x]);
            tags.splice(i + 1..=j, [tj]);
        } else {
            // X, i+1 … j: the loop alone, X → i+1 is i's.
            let mut p2 = vec![x];
            p2.extend_from_slice(&pts[i + 1..=j]);
            let mut t2 = vec![tags[i]];
            t2.extend_from_slice(&tags[i + 1..j]);
            t2.push(tags[j]);
            *pts = p2;
            *tags = t2;
        }
    }
    Err("a road curves tighter than its half width")
}

/// How many loops [`untangle`] cuts off at most.
const UNTANGLE_MAX: usize = 64;

fn disc_poly(c: P2, r: f64) -> Poly {
    let n = ((std::f64::consts::TAU * r / 0.75).ceil() as usize).max(24);
    // Its corners outside the circle by a little, its pieces' middles
    // within it: the polygon holds the whole circle less 1 – 2 mm.
    let rr = r / (std::f64::consts::PI / n as f64).cos();
    let a0 = 0.1234;
    let pts: Vec<P2> = (0..n)
        .map(|k| {
            let a = a0 + std::f64::consts::TAU * k as f64 / n as f64;
            [c[0] + rr * a.cos(), c[1] + rr * a.sin()]
        })
        .collect();
    Poly::new(pts, vec![None; n])
}

/// Where pieces `a0`–`a1` and `b0`–`b1` cross or touch: the parameters
/// along both.
fn crossing(a0: P2, a1: P2, b0: P2, b1: P2) -> Option<(f64, f64)> {
    let (da, db) = (sub(a1, a0), sub(b1, b0));
    let den = cross(da, db);
    if den.abs() < 1e-12 {
        return None;
    }
    let w = sub(b0, a0);
    let (t, u) = (cross(w, db) / den, cross(w, da) / den);
    let e = 1e-9;
    ((-e..=1.0 + e).contains(&t) && (-e..=1.0 + e).contains(&u))
        .then(|| (t.clamp(0.0, 1.0), u.clamp(0.0, 1.0)))
}

/// The boundary of the union of `bands` and of the discs (`centre`,
/// radius) – see the module docs. `Err`: the union is not one piece, its
/// boundary does not close, or a band cannot be drawn.
pub fn union_loops(bands: &[Band], discs: &[(P2, f64)]) -> Result<Loops, &'static str> {
    let mut polys: Vec<Poly> = Vec::with_capacity(bands.len() + discs.len());
    for b in bands {
        polys.push(band_poly(b)?);
    }
    for &(c, r) in discs {
        polys.push(disc_poly(c, r));
    }
    // Split points per piece: (parameter, point).
    let mut splits: Vec<Vec<Vec<(f64, P2)>>> = polys
        .iter()
        .map(|p| {
            (0..p.pts.len())
                .map(|k| {
                    let n = p.pts.len();
                    vec![(0.0, p.pts[k]), (1.0, p.pts[(k + 1) % n])]
                })
                .collect()
        })
        .collect();
    for a in 0..polys.len() {
        for b in a + 1..polys.len() {
            let (pa, pb) = (&polys[a], &polys[b]);
            if pa.hi[0] < pb.lo[0] - 1e-6
                || pb.hi[0] < pa.lo[0] - 1e-6
                || pa.hi[1] < pb.lo[1] - 1e-6
                || pb.hi[1] < pa.lo[1] - 1e-6
            {
                continue;
            }
            let (na, nb) = (pa.pts.len(), pb.pts.len());
            for i in 0..na {
                let (a0, a1) = (pa.pts[i], pa.pts[(i + 1) % na]);
                let (alo, ahi) = (
                    [a0[0].min(a1[0]), a0[1].min(a1[1])],
                    [a0[0].max(a1[0]), a0[1].max(a1[1])],
                );
                if ahi[0] < pb.lo[0] || alo[0] > pb.hi[0] || ahi[1] < pb.lo[1] || alo[1] > pb.hi[1]
                {
                    continue;
                }
                for j in 0..nb {
                    let (b0, b1) = (pb.pts[j], pb.pts[(j + 1) % nb]);
                    if b0[0].max(b1[0]) < alo[0]
                        || b0[0].min(b1[0]) > ahi[0]
                        || b0[1].max(b1[1]) < alo[1]
                        || b0[1].min(b1[1]) > ahi[1]
                    {
                        continue;
                    }
                    if let Some((t, u)) = crossing(a0, a1, b0, b1) {
                        // One point for both pieces (an end of either
                        // where it lies there).
                        let x = if t == 0.0 {
                            a0
                        } else if t == 1.0 {
                            a1
                        } else if u == 0.0 {
                            b0
                        } else if u == 1.0 {
                            b1
                        } else {
                            add(a0, mul(sub(a1, a0), t))
                        };
                        splits[a][i].push((t, x));
                        splits[b][j].push((u, x));
                    }
                }
            }
        }
    }
    // The kept pieces: (from, to, tag).
    let mut kept: Vec<(P2, P2, Option<usize>)> = Vec::new();
    for (a, p) in polys.iter().enumerate() {
        for (k, s) in splits[a].iter_mut().enumerate() {
            s.sort_by(|x, y| x.0.total_cmp(&y.0));
            for w in s.windows(2) {
                let (x0, x1) = (w[0].1, w[1].1);
                if norm(sub(x1, x0)) < 1e-7 {
                    continue;
                }
                let mid = mul(add(x0, x1), 0.5);
                let covered = polys.iter().enumerate().any(|(b, q)| {
                    b != a
                        && match q.contains(mid) {
                            Some(c) => c,
                            // On another's boundary (two pieces on each
                            // other): the lower polygon keeps it.
                            None => b < a,
                        }
                });
                if !covered {
                    kept.push((x0, x1, p.tags[k]));
                }
            }
        }
    }
    if kept.is_empty() {
        return Err("the union has no outline");
    }
    // Chain them: from each piece's end, the piece starting there that
    // turns rightmost.
    let key = |q: P2| ((q[0] * 1e6).round() as i64, (q[1] * 1e6).round() as i64);
    let mut starts: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, k) in kept.iter().enumerate() {
        starts.entry(key(k.0)).or_default().push(i);
    }
    let outgoing = |q: P2| -> Vec<usize> {
        let (x, z) = key(q);
        let mut v = Vec::new();
        for dx in -1..=1 {
            for dz in -1..=1 {
                if let Some(l) = starts.get(&(x + dx, z + dz)) {
                    v.extend(
                        l.iter()
                            .copied()
                            .filter(|&i| norm(sub(kept[i].0, q)) < 2e-6),
                    );
                }
            }
        }
        v.sort_unstable();
        v
    };
    let mut used = vec![false; kept.len()];
    let mut loops: Vec<Vec<(P2, Option<usize>)>> = Vec::new();
    for first in 0..kept.len() {
        if used[first] {
            continue;
        }
        let mut lp: Vec<(P2, Option<usize>)> = Vec::new();
        let mut cur = first;
        let mut guard = 0;
        loop {
            used[cur] = true;
            lp.push((kept[cur].0, kept[cur].2));
            let end = kept[cur].1;
            let din = unit(sub(kept[cur].1, kept[cur].0));
            if norm(sub(end, kept[first].0)) < 2e-6 && lp.len() > 2 {
                break;
            }
            let cand = outgoing(end);
            let next = cand
                .into_iter()
                .filter(|&i| !used[i] || i == first)
                .min_by(|&x, &y| {
                    let turn = |i: usize| {
                        let d = unit(sub(kept[i].1, kept[i].0));
                        cross(din, d).atan2(dot(din, d))
                    };
                    turn(x).total_cmp(&turn(y)).then(x.cmp(&y))
                });
            match next {
                Some(i) if i == first => break,
                Some(i) => cur = i,
                None => return Err("the union's outline does not close"),
            }
            guard += 1;
            if guard > kept.len() {
                return Err("the union's outline does not close");
            }
        }
        loops.push(lp);
    }
    let mut outer: Option<Vec<(P2, Option<usize>)>> = None;
    let mut holes = Vec::new();
    let mut painted = Vec::new();
    for lp in loops {
        let pts: Vec<P2> = lp.iter().map(|x| x.0).collect();
        let a = signed_area(&pts);
        if a > 0.0 {
            if a < 0.5 {
                // A sliver of rounding: no part of the surface.
                continue;
            }
            if outer.is_some() {
                return Err("the surface falls apart");
            }
            outer = Some(lp);
        } else if -a >= HOLE_MIN_M2 {
            let mut h: Vec<P2> = simplify(pts.iter().map(|&q| (q, None)).collect())
                .into_iter()
                .map(|x| x.0)
                .collect();
            h.reverse();
            // Narrower than a metre: paved over, a painted island (R11).
            if loop_width(&h) < ISLAND_MIN_WIDTH_M {
                painted.push(h);
            } else {
                holes.push(h);
            }
        }
    }
    let outer = outer.ok_or("the union has no outline")?;
    // A point lies on arm i's mouth if a piece of that mouth starts or
    // ends there.
    let n = outer.len();
    let mut pts: Vec<(P2, Option<usize>)> = Vec::with_capacity(n);
    for k in 0..n {
        let into = outer[(k + n - 1) % n].1;
        pts.push((outer[k].0, outer[k].1.or(into)));
    }
    holes.sort_by(|a, b| {
        a[0][0]
            .total_cmp(&b[0][0])
            .then(a[0][1].total_cmp(&b[0][1]))
    });
    painted.sort_by(|a: &Vec<P2>, b: &Vec<P2>| {
        a[0][0]
            .total_cmp(&b[0][0])
            .then(a[0][1].total_cmp(&b[0][1]))
    });
    Ok(Loops {
        outer: simplify(pts),
        holes,
        painted,
    })
}

/// Drops points within 5 cm of the one before (a mouth point wins) and
/// points on a straight line between their neighbours (not on a mouth).
fn simplify(pts: Vec<(P2, Option<usize>)>) -> Vec<(P2, Option<usize>)> {
    let mut out: Vec<(P2, Option<usize>)> = Vec::with_capacity(pts.len());
    for (x, m) in pts {
        if let Some(last) = out.last_mut()
            && norm(sub(last.0, x)) < 0.05
        {
            if m.is_some() && last.1.is_none() {
                *last = (x, m);
            }
            continue;
        }
        out.push((x, m));
    }
    while out.len() >= 2 && norm(sub(out[0].0, out[out.len() - 1].0)) < 0.05 {
        let l = out.pop().expect("point");
        if l.1.is_some() && out[0].1.is_none() {
            out[0] = l;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(l: &Loops) -> f64 {
        signed_area(&l.outer.iter().map(|x| x.0).collect::<Vec<_>>())
            - l.holes.iter().map(|h| signed_area(h)).sum::<f64>()
    }

    #[test]
    fn a_crossing_of_two_bands_is_a_plus() {
        let bands = vec![
            Band {
                line: vec![[0.0, 0.0], [20.0, 0.0]],
                half: 3.0,
                mouth: Some(0),
            },
            Band {
                line: vec![[0.0, 0.0], [0.0, 20.0]],
                half: 3.0,
                mouth: Some(1),
            },
            Band {
                line: vec![[0.0, 0.0], [-20.0, 0.0]],
                half: 3.0,
                mouth: Some(2),
            },
            Band {
                line: vec![[0.0, 0.0], [0.0, -20.0]],
                half: 3.0,
                mouth: Some(3),
            },
        ];
        let l = union_loops(&bands, &[([0.0, 0.0], 3.05)]).expect("union");
        assert!(l.holes.is_empty());
        // Two crossing bands 40 × 6, their 6 × 6 middle once.
        let a = area(&l);
        assert!((a - (2.0 * 240.0 - 36.0)).abs() < 0.5, "{a}");
        // Every mouth one run.
        let mut runs = Vec::new();
        for x in &l.outer {
            if let Some(m) = x.1
                && runs.last() != Some(&m)
            {
                runs.push(m);
            }
        }
        if runs.len() > 4 && runs.first() == runs.last() {
            runs.pop();
        }
        let mut sorted = runs.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, vec![0, 1, 2, 3], "{runs:?}");
    }

    /// A road curving tighter than its half width (a right-angle bend of
    /// radius 2 m, 7 m wide): its band's inner side pinches instead of
    /// turning a loop, the band is one simple outline holding the whole
    /// carriageway.
    #[test]
    fn a_band_round_a_tight_bend_pinches_on_its_inner_side() {
        let mut line = vec![[-20.0, 0.0], [0.0, 0.0]];
        for k in 1..9 {
            let a = -std::f64::consts::FRAC_PI_2 + std::f64::consts::FRAC_PI_2 * f64::from(k) / 9.0;
            line.push([2.0 * a.cos(), 2.0 + 2.0 * a.sin()]);
        }
        line.extend([[2.0, 2.0], [2.0, 20.0]]);
        let b = Band {
            line: line.clone(),
            half: 3.5,
            mouth: Some(0),
        };
        let l = union_loops(&[b], &[]).expect("one outline");
        let pts: Vec<P2> = l.outer.iter().map(|x| x.0).collect();
        assert!(super::super::plane_mesh::crossing_pieces(&pts).is_empty());
        assert!(l.outer.iter().any(|x| x.1 == Some(0)), "the mouth kept");
        // Every point of the carriageway (1 cm inside its edges) inside.
        let inside = |q: P2| {
            let mut c = false;
            for k in 0..pts.len() {
                let (a, b) = (pts[k], pts[(k + 1) % pts.len()]);
                if (a[1] > q[1]) != (b[1] > q[1])
                    && q[0] < a[0] + (q[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
                {
                    c = !c;
                }
            }
            c
        };
        for w in line.windows(2) {
            let d = unit(sub(w[1], w[0]));
            let side = [-d[1], d[0]];
            for t in [0.25, 0.5, 0.75] {
                let c = add(w[0], mul(sub(w[1], w[0]), t));
                for s in [-3.4, 0.0, 3.4] {
                    let q = add(c, mul(side, s));
                    assert!(inside(q), "{q:?} not inside");
                }
            }
        }
    }

    /// Two carriageways 20 m long side by side, joined at both ends by a
    /// road across: the island between them (`gap` wide).
    fn two_carriageways(gap: f64) -> Loops {
        let z = 5.0 + gap;
        let bands = vec![
            Band {
                line: vec![[0.0, 0.0], [20.0, 0.0]],
                half: 2.5,
                mouth: None,
            },
            Band {
                line: vec![[0.0, z], [20.0, z]],
                half: 2.5,
                mouth: None,
            },
            Band {
                line: vec![[0.0, -10.0], [0.0, z + 10.0]],
                half: 2.5,
                mouth: Some(0),
            },
            Band {
                line: vec![[20.0, -10.0], [20.0, z + 10.0]],
                half: 2.5,
                mouth: Some(1),
            },
        ];
        union_loops(&bands, &[]).expect("union")
    }

    /// R11 (W2c (2)): a mapped island narrower than a metre (0.8 m between
    /// two carriageways) is paved over and becomes a painted island; one
    /// of 3 m stays an island (a hole with its kerb, R6 / R7).
    #[test]
    fn an_island_under_1_m_is_painted() {
        let l = two_carriageways(0.8);
        assert!(l.holes.is_empty(), "{:?}", l.holes);
        assert_eq!(l.painted.len(), 1);
        let w = loop_width(&l.painted[0]);
        assert!((0.7..0.9).contains(&w), "{w}");
        assert!(super::super::plane_mesh::simple_ccw(&l.painted[0]));
        let l = two_carriageways(3.0);
        assert_eq!(l.holes.len(), 1);
        assert!(l.painted.is_empty());
        assert!((loop_width(&l.holes[0]) - 3.0).abs() < 0.1);
    }

    #[test]
    fn a_ring_keeps_its_island_as_a_hole() {
        // A ring of radius 15 m, 7 m wide, as 8 bands between 8 vertices.
        let n = 8;
        let at = |k: usize| {
            let a = std::f64::consts::TAU * k as f64 / n as f64;
            [15.0 * a.cos(), 15.0 * a.sin()]
        };
        let mut bands = Vec::new();
        for k in 0..n {
            let (a0, a1) = (
                std::f64::consts::TAU * k as f64 / n as f64,
                std::f64::consts::TAU * (k + 1) as f64 / n as f64,
            );
            let line: Vec<P2> = (0..=8)
                .map(|i| {
                    let a = a0 + (a1 - a0) * i as f64 / 8.0;
                    [15.0 * a.cos(), 15.0 * a.sin()]
                })
                .collect();
            bands.push(Band {
                line,
                half: 3.5,
                mouth: None,
            });
        }
        let discs: Vec<(P2, f64)> = (0..n).map(|k| (at(k), 3.55)).collect();
        let l = union_loops(&bands, &discs).expect("union");
        assert_eq!(l.holes.len(), 1);
        let island = signed_area(&l.holes[0]);
        // The island: radius 11.5 m.
        assert!(
            (island - std::f64::consts::PI * 11.5 * 11.5).abs() < 15.0,
            "{island}"
        );
        assert!(super::super::plane_mesh::simple_ccw(&l.holes[0]));
        let outer: Vec<P2> = l.outer.iter().map(|x| x.0).collect();
        assert!(super::super::plane_mesh::simple_ccw(&outer));
    }

    #[test]
    fn two_bands_apart_fall_apart() {
        let bands = vec![
            Band {
                line: vec![[0.0, 0.0], [10.0, 0.0]],
                half: 2.0,
                mouth: Some(0),
            },
            Band {
                line: vec![[0.0, 20.0], [10.0, 20.0]],
                half: 2.0,
                mouth: Some(1),
            },
        ];
        assert_eq!(union_loops(&bands, &[]), Err("the surface falls apart"));
    }
}
