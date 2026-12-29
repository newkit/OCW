//! Short, tangent-matched roundings. Test both the approach and the
//! departure against protected space before moving a mapped corner.

use std::collections::HashMap;

use super::{DVec2, Exception, Network, Point, Section};
use crate::incremental::seg_seg_dist;

const CELL_M: f64 = 32.;
const CHORD_ERROR_M: f64 = 0.04;
const SAMPLE_M: f64 = 3.;

struct Segment {
    way: Option<i64>,
    a: Point,
    b: Point,
    half: f64,
}

#[derive(Default)]
pub(super) struct Obstacles {
    edges: Vec<Segment>,
    cells: HashMap<(i32, i32), Vec<usize>>,
}

fn cells(a: Point, b: Point, r: f64) -> impl Iterator<Item = (i32, i32)> {
    let c = |x: f64| (x / CELL_M).floor() as i32;
    let [x, z] = [0, 1].map(|i| c(a[i].min(b[i]) - r)..=c(a[i].max(b[i]) + r));
    x.flat_map(move |i| z.clone().map(move |j| (i, j)))
}

impl Obstacles {
    pub(super) fn new(network: &Network) -> Self {
        let mut out = Self::default();
        let mut add = |a: Point, b: Point, half, way| {
            // Cover long diagonals in short pieces. Filling their entire
            // bounding boxes wastes memory on very large water bodies.
            let (u, v) = (DVec2::from(a), DVec2::from(b));
            let n = (u.distance(v) / CELL_M).ceil().max(1.) as usize;
            for i in 0..n {
                let p = u.lerp(v, i as f64 / n as f64);
                let q = u.lerp(v, (i + 1) as f64 / n as f64);
                for cell in cells(p.into(), q.into(), half) {
                    let bucket = out.cells.entry(cell).or_default();
                    if bucket.last() != Some(&out.edges.len()) {
                        bucket.push(out.edges.len());
                    }
                }
            }
            out.edges.push(Segment { way, a, b, half });
        };
        for line in network.channels.values().filter(|w| !w.covered) {
            for pair in line.nodes.windows(2) {
                add(
                    network.nodes[&pair[0]].point,
                    network.nodes[&pair[1]].point,
                    line.width_m * 0.5,
                    Some(line.way),
                );
            }
        }
        for basin in &network.basins {
            for ring in &basin.shape.rings {
                for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
                    add(a, b, 0., None);
                }
            }
        }
        out
    }

    pub(super) fn intersects(&self, way: i64, a: Point, b: Point, r: f64) -> bool {
        cells(a, b, r).any(|cell| {
            self.cells.get(&cell).is_some_and(|ids| {
                ids.iter().any(|&i| {
                    let e = &self.edges[i];
                    e.way != Some(way) && seg_seg_dist(a, b, e.a, e.b) <= r + e.half
                })
            })
        })
    }
}

/// Local checks of successive sections do not catch a stream looping
/// back into a previous bend. Check the outside contour including its
/// end caps, ignoring only the shared endpoints of adjacent segments.
pub(super) fn overlaps(rows: &[Section], r: f64) -> bool {
    let outline: Vec<_> = rows
        .iter()
        .map(|s| s.at(-r))
        .chain(rows.iter().rev().map(|s| s.at(r)))
        .collect();
    let n = outline.len();
    let mut index: HashMap<_, Vec<usize>> = HashMap::new();
    for i in 0..n {
        let (a, b) = (outline[i], outline[(i + 1) % n]);
        for key in cells(a, b, 0.) {
            let earlier = index.entry(key).or_default();
            if earlier.iter().any(|&j| {
                j + 1 < i
                    && !(j == 0 && i + 1 == n)
                    && seg_seg_dist(a, b, outline[j], outline[j + 1]) < 1e-6
            }) {
                return true;
            }
            earlier.push(i);
        }
    }
    false
}

/// At t=1/2 the distance from the original node is cut*sin(turn/2)/2.
/// The radius there must leave room for the inside bank.
fn round(a: DVec2, b: DVec2, c: DVec2, half: f64) -> Option<Vec<DVec2>> {
    let (u, v) = ((b - a).try_normalize()?, (c - b).try_normalize()?);
    let sine = (u - v).length() * 0.5;
    if sine < 0.045 {
        return None;
    }
    let tolerance = 0.5_f64.min(0.5 * half);
    let cut = (0.45 * b.distance(a).min(b.distance(c))).min(2. * tolerance / sine);
    if cut * (1. - sine * sine) / sine <= half + super::MARGIN_M {
        return None;
    }
    let (start, end) = (b - cut * u, b + cut * v);
    let n = ((cut * sine * 0.5 / CHORD_ERROR_M).sqrt().ceil() as usize).max(2);
    Some(
        (0..=n)
            .map(|i| {
                let t = i as f64 / n as f64;
                start.lerp(b, t).lerp(b.lerp(end, t), t)
            })
            .collect(),
    )
}

pub(super) fn path(
    points: &[DVec2],
    half: f64,
    blocked: impl Fn(Point, Point) -> bool,
) -> Result<Vec<DVec2>, Exception> {
    let mut pts = points.to_vec();
    pts.dedup();
    if pts.len() < 2 || pts.iter().any(|p| !p.is_finite()) {
        return Err(Exception::FoldedBank);
    }
    let mut out = vec![pts[0]];
    let mut emit = |to: DVec2| {
        let from = *out.last().unwrap();
        let steps = (from.distance(to) / SAMPLE_M).ceil() as usize;
        for i in 1..steps {
            out.push(from.lerp(to, i as f64 / steps as f64));
        }
        out.push(to);
    };
    for w in pts.windows(3) {
        let (a, b, c) = (w[0], w[1], w[2]);
        if let Some(curve) = round(a, b, c, half)
            && !blocked(curve[0].into(), b.into())
            && !blocked(b.into(), curve[curve.len() - 1].into())
            && curve.windows(2).all(|s| !blocked(s[0].into(), s[1].into()))
        {
            for p in curve {
                emit(p);
            }
        } else {
            emit(b);
        }
    }
    emit(*pts.last().unwrap());
    Ok(out)
}
