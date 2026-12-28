//! Associate a span with the original *directed* way by replaying the
//! very same resampling as WATR. Nearby parallel streams are never a
//! substitute. Leave ambiguous matches, wider areas and junctions alone.

use std::collections::{BTreeMap, BTreeSet};

use glam::DVec2;
use ocw_world::water_detail::{Surface, WaterTile};
use ocw_world::water_lines::{WaterLine, ribbon_rows};

use super::{Grid, Network, Sample, Skip, Triangle, cells};
use crate::shore::RIBBON_STEP_M;
use crate::spatial::foot_on_segment;
use crate::water::channel::{INSET_M, MARGIN_M, Reach, Section, downhill};

type Key = [u32; 4];

fn key(a: [f64; 2], b: [f64; 2]) -> Key {
    [a[0], a[1], b[0], b[1]].map(|x| (x as f32).to_bits())
}

fn centre(p: [f32; 4]) -> [f64; 2] {
    [p[0], p[2]].map(f64::from)
}

pub(super) struct Sources {
    reaches: Vec<Reach>,
    ways: BTreeMap<Key, Option<i64>>,
    // Spatial index of fitted sections of each way.
    sections: BTreeMap<(i64, i32, i32), Vec<(usize, usize)>>,
}

fn bucket([x, z]: [f64; 2]) -> (i32, i32) {
    ((x / 8.).floor() as i32, (z / 8.).floor() as i32)
}

#[derive(Clone, Copy)]
struct Hit {
    reach: usize,
    distance: f64,
    station: f64,
}

impl Sources {
    pub(super) fn new(network: &Network, reaches: Vec<Reach>) -> Self {
        let mut ways = BTreeMap::new();
        let mut sections = BTreeMap::<_, Vec<_>>::new();
        for (r, reach) in reaches.iter().enumerate() {
            for (i, s) in reach
                .sections
                .iter()
                .enumerate()
                .take(reach.protected.len())
            {
                let (x, z) = bucket(s.centre);
                sections.entry((reach.way, x, z)).or_default().push((r, i));
            }
        }
        let wanted: BTreeSet<_> = reaches.iter().map(|r| r.way).collect();
        for id in wanted {
            let points: Vec<_> = network.channels[&id]
                .nodes
                .iter()
                .map(|n| network.nodes[n].point)
                .collect();
            for w in crate::profile::resample(&points, RIBBON_STEP_M).windows(2) {
                ways.entry(key(w[0], w[1]))
                    .and_modify(|v| *v = None)
                    .or_insert(Some(id));
            }
        }
        Self {
            reaches,
            ways,
            sections,
        }
    }

    fn find(&self, way: i64, point: [f32; 4]) -> Option<Hit> {
        let p = centre(point);
        let (x, z) = bucket(p);
        let mut best: Option<Hit> = None;
        for i in x - 1..=x + 1 {
            for j in z - 1..=z + 1 {
                let Some(entries) = self.sections.get(&(way, i, j)) else {
                    continue;
                };
                for &(r, idx) in entries {
                    let reach = &self.reaches[r];
                    let (a, b) = (reach.sections[idx], reach.sections[idx + 1]);
                    if (2. * a.half_width - f64::from(point[3])).abs() > 0.01 {
                        continue;
                    }
                    let (distance, t, _) = foot_on_segment(p, a.centre, b.centre);
                    if distance > 0.55 || best.is_some_and(|h| h.distance <= distance) {
                        continue;
                    }
                    best = Some(Hit {
                        reach: r,
                        distance,
                        station: a.distance_m + (b.distance_m - a.distance_m) * t,
                    });
                }
            }
        }
        best
    }

    fn span(&self, g: &Grid, id: usize, span: usize, w: &[[f32; 4]]) -> Option<(usize, f64, f64)> {
        let way = (*self.ways.get(&key(centre(w[0]), centre(w[1])))?)?;
        let (a, b) = (self.find(way, w[0])?, self.find(way, w[1])?);
        if a.reach != b.reach || b.station - a.station < 1. {
            return None;
        }
        let r = &self.reaches[a.reach];
        let first = r
            .sections
            .partition_point(|s| s.distance_m <= a.station)
            .saturating_sub(1);
        let end = r.sections.partition_point(|s| s.distance_m < b.station);
        if r.protected[first..end].contains(&true) {
            return None;
        }
        let radius = r.sections[0].half_width + MARGIN_M + 0.6;
        let p = DVec2::from(centre(w[0])) - g.origin;
        let q = DVec2::from(centre(w[1])) - g.origin;
        let [x, z] = ((p.min(q) - radius) / g.step).floor().as_ivec2().to_array();
        let [xx, zz] = ((p.max(q) + radius) / g.step).floor().as_ivec2().to_array();
        if x < 1
            || z < 1
            || xx >= g.n as i32
            || zz >= g.n as i32
            || (x..=xx).any(|i| {
                (z..=zz).any(|j| {
                    let cell = j as u32 * g.n + i as u32;
                    g.protected(i as u32, j as u32)
                        || g.ribbons.get(&cell).is_some_and(|spans| {
                            spans
                                .iter()
                                .any(|&(line, n)| line != id || n.abs_diff(span) > 3)
                        })
                })
            })
        {
            return None;
        }
        Some((a.reach, a.station, b.station))
    }

    pub(super) fn add_runs(
        &self,
        g: &Grid,
        lines: &[WaterLine],
        mut add: impl FnMut(Result<WaterTile, Skip>),
    ) {
        for (id, line) in lines.iter().enumerate() {
            let spans: Vec<_> = line
                .points
                .windows(2)
                .enumerate()
                .map(|(i, w)| self.span(g, id, i, w))
                .collect();
            let rows = ribbon_rows(&line.points);
            let mut j = 0;
            while j < spans.len() {
                let start = j;
                j += 1;
                let Some((r, _, mut to)) = spans[start] else {
                    continue;
                };
                while let Some(Some((next, a, b))) = spans.get(j) {
                    if *next != r || *a != to {
                        break;
                    }
                    to = *b;
                    j += 1;
                }
                // A short interruption is less visible left as one ribbon.
                if j - start < 3 {
                    continue;
                }
                // A conformed road can lift just the end of a valley.
                // Try up to eight 5 m spans of drape for a poor end
                // level. Keep the longest valid run. Every candidate
                // has the same grade, geometry and clearance checks.
                // Never split inside the channel.
                let build = |lo: usize, hi: usize| {
                    let from = spans[lo].unwrap().1;
                    let to = spans[hi - 1].unwrap().2;
                    let mut t = channel(g, &self.reaches[r], [from, to], [rows[lo], rows[hi]])?;
                    if t.cells.keys().any(|k| {
                        g.ribbons
                            .get(k)
                            .is_some_and(|others| others.iter().any(|&(line, _)| line != id))
                    }) {
                        return Err(Skip::Overlap);
                    }
                    t.replaced.extend((lo..hi).map(|i| [id as u32, i as u32]));
                    Ok(t)
                };
                let mut candidate = build(start, j);
                if matches!(candidate, Err(Skip::Transition)) {
                    'retry: for trim in 1..=8.min(j - start - 3) {
                        for head in 0..=trim {
                            if let Ok(t) = build(start + head, j - (trim - head)) {
                                candidate = Ok(t);
                                break 'retry;
                            }
                        }
                    }
                }
                add(candidate);
            }
        }
    }
}

type Row = [Sample; 5];

fn row(s: Section, speed: f64) -> Row {
    let dir = -DVec2::from(s.right).perp();
    let mut result = s.bed().map(|[x, bed, z]| Sample {
        p: DVec2::new(x, z),
        bed,
        level: s.level,
        flow: dir * speed,
        station_m: s.distance_m,
        shore_m: 0.,
    });
    for (i, d) in [-MARGIN_M, 0., s.half_width, 0., -MARGIN_M]
        .into_iter()
        .enumerate()
    {
        result[i].shore_m = d;
        if i != 2 {
            result[i].flow *= 0.35;
        }
    }
    result
}

// The last section meets the three existing WATR vertices exactly. Match
// their drape even on a cross slope. Only the transition has a crossfall.
fn join(g: &Grid, old: [[f32; 3]; 3], station: f64) -> Result<Row, Skip> {
    let xz = |p: [f32; 3]| DVec2::from([p[0], p[2]].map(f64::from));
    let edge = xz(old[2]) - xz(old[0]);
    let right = edge.try_normalize().ok_or(Skip::Transition)?;
    let mut samples = row(
        Section {
            centre: xz(old[1]).into(),
            right: right.into(),
            half_width: edge.length() * 0.5,
            level: 0.,
            depth: 0.,
            distance_m: station,
        },
        // The draped neighbour has no current data. Let the moving
        // pattern fade to rest before this shared row.
        0.,
    );
    for (s, p) in samples[1..4].iter_mut().zip(old) {
        s.p = xz(p);
        let h = g.pkg.surface_height(s.p.x, s.p.y).ok_or(Skip::Border)?;
        s.level = f64::from(p[1].max(h as f32 + 0.08));
        // Taper into the original ground. A full-height bank here
        // would stick up through the adjacent draped span.
        // Two centimetres of clearance also allow for the change
        // in dry triangle diagonals across a rolling hillside.
        s.bed = h - 0.02;
    }
    samples[2].bed = samples[2].level - 0.35;
    for (bank, edge) in [(0, 1), (4, 3)] {
        let p = samples[bank].p;
        samples[bank].level = samples[edge].level;
        samples[bank].bed = g.pkg.surface_height(p.x, p.y).ok_or(Skip::Border)? - 0.02;
    }
    Ok(samples)
}

fn channel(
    g: &Grid,
    r: &Reach,
    [from, to]: [f64; 2],
    [first, last]: [[[f32; 3]; 3]; 2],
) -> Result<WaterTile, Skip> {
    let start = join(g, first, from)?;
    let end = join(g, last, to)?;
    // The survey established a credible direction, shape and profile on
    // the DEM. Roads can subsequently move the hillside by several metres.
    // Refit on the ground the bike sees, using the *same* limits and the
    // exact two draped end levels. Never carve to a buried pre-road bed.
    let begin = r.sections.partition_point(|s| s.distance_m <= from + 1.5);
    let finish = r.sections.partition_point(|s| s.distance_m < to - 1.5);
    let middle = &r.sections[begin..finish];
    let mut raw = vec![start[2].level];
    let mut distance = vec![0.];
    for s in middle {
        let [x, z] = s.centre;
        let h = g.pkg.surface_height(x, z).ok_or(Skip::Border)? - INSET_M;
        raw.push(s.level.clamp(h - 0.1, h + 0.1));
        distance.push(s.distance_m - from);
    }
    raw.push(end[2].level);
    distance.push(to - from);
    let levels = downhill(&raw, &distance, [None, None], false).map_err(|_| Skip::Transition)?;
    let mut rows = vec![start];
    for (i, &section) in middle.iter().enumerate() {
        let mut s = section;
        s.level = levels[i + 1];
        let slope = (levels[i] - levels[i + 2]) / (distance[i + 2] - distance[i]);
        let speed = (0.12 + slope.sqrt() * 3.5 * s.half_width.sqrt()).min(1.8);
        rows.push(row(s, speed));
    }
    rows.push(end);
    let mut triangles = Vec::new();
    for pair in rows.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        for i in 0..4 {
            let surface = if (1..=2).contains(&i) {
                Surface::Stream
            } else {
                Surface::Bank
            };
            for vertices in [[a[i], a[i + 1], b[i]], [a[i + 1], b[i + 1], b[i]]] {
                let [p, q, t] = vertices.map(|v| v.p);
                if (q - p).perp_dot(t - p) >= -1e-6 {
                    return Err(Skip::Geometry);
                }
                triangles.push(Triangle { vertices, surface });
            }
        }
    }
    cells::build(g, &triangles, None)
}
