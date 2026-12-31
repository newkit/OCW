//! Associate a span with the original *directed* way by replaying the
//! very same resampling as WATR. Nearby parallel streams are never a
//! substitute. Leave ambiguous matches, wider areas and junctions alone.

use std::collections::{BTreeMap, BTreeSet};

use glam::DVec2;
use ocw_world::water_detail::{Surface, TAPER_M, WaterTile};
use ocw_world::water_lines::{WaterLine, ribbon_rows};

use super::{Grid, Network, Plain, PlainRun, Sample, Skip, Triangle, cells};
use crate::shore::RIBBON_STEP_M;
use crate::spatial::foot_on_segment;
use crate::water::channel::{Exception, INSET_M, MARGIN_M, Profiles, Reach, Section, downhill};

/// A run shorter than this stays a plain ribbon.
pub const MIN_RUN_M: f64 = 50.;
/// The least length of one that joins a pond or the stream's own end.
pub const MIN_END_RUN_M: f64 = 25.;
/// So near to the end of a reach a run counts as reaching it.
const NATURAL_END_M: f64 = 12.;
/// A plain piece between two runs shorter than this is a break the rider
/// sees; the build counts them by reason.
const SHORT_BREAK_M: f64 = 25.;
/// A stream's surface stands at most this far above the ground at its lower
/// shore: on a cross slope it lies in the slope, not on a wall above it.
pub const MAX_RAISED_M: f64 = 0.5;
/// The steepest crossfall of the row that meets the plain ribbon.
const MAX_CROSSFALL: f64 = 1.;

type Key = [u32; 4];

fn key(a: [f64; 2], b: [f64; 2]) -> Key {
    [a[0], a[1], b[0], b[1]].map(|x| (x as f32).to_bits())
}

fn centre(p: [f32; 4]) -> [f64; 2] {
    [p[0], p[2]].map(f64::from)
}

/// A mapped course without a fit, and why.
type Unfitted = (Vec<[f64; 2]>, Exception);

pub(super) struct Sources {
    reaches: Vec<Reach>,
    ways: BTreeMap<Key, Option<i64>>,
    // Spatial index of fitted sections of each way.
    sections: BTreeMap<(i64, i32, i32), Vec<(usize, usize)>>,
    /// The mapped course of the reaches without a fit, by way.
    unsolved: BTreeMap<i64, Vec<Unfitted>>,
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
    pub(super) fn new(network: &Network, profiles: Profiles) -> Self {
        let Profiles {
            reaches,
            skipped,
            gaps,
        } = profiles;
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
        let mut unsolved = BTreeMap::<i64, Vec<_>>::new();
        for (way, course, why) in gaps {
            unsolved.entry(way).or_default().push((course, why));
        }
        for (way, ends, why) in skipped {
            let nodes = &network.channels[&way].nodes;
            // A closed way starts and ends at the same node.
            let from = nodes.iter().position(|&n| n == ends[0]);
            let to = nodes.iter().rposition(|&n| n == ends[1]);
            if let (Some(from), Some(to)) = (from, to)
                && from < to
            {
                let course = nodes[from..=to].iter().map(|n| network.nodes[n].point);
                unsolved
                    .entry(way)
                    .or_default()
                    .push((course.collect(), why));
            }
        }
        let wanted: BTreeSet<_> = reaches
            .iter()
            .map(|r| r.way)
            .chain(unsolved.keys().copied())
            .collect();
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
            unsolved,
        }
    }

    /// Why a span of `way` has no fitted reach.
    fn missing(&self, way: i64, a: [f64; 2], b: [f64; 2]) -> Plain {
        let mid = DVec2::from(a).midpoint(b.into()).to_array();
        self.unsolved
            .get(&way)
            .into_iter()
            .flatten()
            .flat_map(|(course, why)| course.windows(2).map(move |w| (w[0], w[1], why)))
            .map(|(a, b, why)| (foot_on_segment(mid, a, b).0, *why))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .filter(|(d, _)| *d < 3.)
            .map_or(Plain::Unmatched, |(_, why)| Plain::Unsolved(why))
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

    fn way(&self, w: &[[f32; 4]]) -> Option<i64> {
        *self.ways.get(&key(centre(w[0]), centre(w[1])))?
    }

    fn span(
        &self,
        g: &Grid,
        id: usize,
        span: usize,
        w: &[[f32; 4]],
    ) -> Result<(usize, f64, f64), Plain> {
        let way = self.way(w).ok_or(Plain::Unmatched)?;
        let (Some(a), Some(b)) = (self.find(way, w[0]), self.find(way, w[1])) else {
            return Err(self.missing(way, centre(w[0]), centre(w[1])));
        };
        if a.reach != b.reach || b.station - a.station < 1. {
            return Err(self.missing(way, centre(w[0]), centre(w[1])));
        }
        let r = &self.reaches[a.reach];
        let first = r
            .sections
            .partition_point(|s| s.distance_m <= a.station)
            .saturating_sub(1);
        let end = r.sections.partition_point(|s| s.distance_m < b.station);
        if r.protected[first..end].contains(&true) {
            return Err(Plain::Protected);
        }
        let radius = r.sections[0].half_width + MARGIN_M + 0.6;
        let p = DVec2::from(centre(w[0])) - g.origin;
        let q = DVec2::from(centre(w[1])) - g.origin;
        let [x, z] = ((p.min(q) - radius) / g.step).floor().as_ivec2().to_array();
        let [xx, zz] = ((p.max(q) + radius) / g.step).floor().as_ivec2().to_array();
        if x < 1 || z < 1 || xx + 1 >= g.n as i32 || zz + 1 >= g.n as i32 {
            return Err(Plain::Border);
        }
        for i in x..=xx {
            for j in z..=zz {
                if g.protected(i as u32, j as u32) {
                    return Err(Plain::Protected);
                }
                let cell = j as u32 * g.n + i as u32;
                if g.ribbons.get(&cell).is_some_and(|spans| {
                    spans
                        .iter()
                        .any(|&(line, n)| line != id || n.abs_diff(span) > 3)
                }) {
                    return Err(Plain::Neighbour);
                }
            }
        }
        Ok((a.reach, a.station, b.station))
    }

    /// Whether a run over these stations of a reach begins at a source or a
    /// pond, or runs out in a pond or where the stream itself ends.
    fn natural_end(&self, reach: usize, from: f64, to: f64) -> bool {
        let r = &self.reaches[reach];
        let last = r.sections[r.sections.len() - 1].distance_m;
        (r.open[0] && from < NATURAL_END_M) || (r.open[1] && to > last - NATURAL_END_M)
    }

    /// Adds the runs of every line and returns each span's stretch with
    /// whether it got a bed, else the reason why it stays plain; and the
    /// short breaks between two runs of a stream by their first reason.
    pub(super) fn add_runs(
        &self,
        g: &Grid,
        lines: &[WaterLine],
        mut add: impl FnMut(Result<WaterTile, Skip>) -> Result<(), Skip>,
    ) -> (Vec<(PlainRun, bool)>, BTreeMap<Plain, usize>) {
        let mut out = Vec::new();
        let mut breaks = BTreeMap::new();
        for (id, line) in lines.iter().enumerate() {
            // The wide rivers have a surface of their own.
            if f64::from(line.width_m) >= crate::landuse::SURFACE_MIN_WIDTH_M {
                continue;
            }
            let spans: Vec<_> = line
                .points
                .windows(2)
                .enumerate()
                .map(|(i, w)| self.span(g, id, i, w))
                .collect();
            let mut state: Vec<Result<(), Plain>> = spans.iter().map(|s| s.map(|_| ())).collect();
            let rows = ribbon_rows(&line.points);
            let mut j = 0;
            while j < spans.len() {
                let start = j;
                j += 1;
                let Ok((r, _, mut to)) = spans[start] else {
                    continue;
                };
                while let Some(Ok((next, a, b))) = spans.get(j) {
                    if *next != r || *a != to {
                        break;
                    }
                    to = *b;
                    j += 1;
                }
                let stations = |lo: usize, hi: usize| -> [f64; 2] {
                    [spans[lo].unwrap().1, spans[hi - 1].unwrap().2]
                };
                // An isolated short piece looks like a trough in a meadow.
                let long = |lo: usize, hi: usize| {
                    let [from, to] = stations(lo, hi);
                    let least = if self.natural_end(r, from, to) {
                        MIN_END_RUN_M
                    } else {
                        MIN_RUN_M
                    };
                    to - from >= least - 0.01
                };
                let build = |lo: usize, hi: usize| {
                    let at = stations(lo, hi);
                    let mut t = channel(g, &self.reaches[r], at, [rows[lo], rows[hi]])?;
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
                // Each candidate has the same grade, geometry and clearance
                // checks. Where the whole run fails, a road's bank or a
                // neighbour spoils one place: keep the longest part before
                // it and go on behind it.
                state[start..j].fill(Err(Plain::Short));
                let mut lo = start;
                let mut refused = None;
                while lo < j && long(lo, j) {
                    let mut found = None;
                    let mut why = Skip::Transition;
                    match build(lo, j) {
                        Ok(t) => found = Some((j, t)),
                        Err(e) => {
                            why = e;
                            let mut short = (lo + 1..j).find(|&hi| long(lo, hi)).unwrap_or(j);
                            let mut far = j;
                            while short < far {
                                let hi = (short + far) / 2;
                                match build(lo, hi) {
                                    Ok(t) => {
                                        found = Some((hi, t));
                                        short = hi + 1;
                                    }
                                    Err(_) => far = hi,
                                }
                            }
                        }
                    }
                    let done = found.and_then(|(hi, t)| match add(Ok(t)) {
                        Ok(()) => Some(hi),
                        Err(e) => {
                            why = e;
                            None
                        }
                    });
                    if let Some(hi) = done {
                        state[lo..hi].fill(Ok(()));
                        if hi < j {
                            state[hi] = Err(Plain::Rejected(why));
                        }
                        lo = hi + 1;
                    } else {
                        state[lo] = Err(Plain::Rejected(why));
                        refused.get_or_insert(why);
                        lo += 1;
                    }
                }
                if let Some(why) = refused {
                    let _ = add(Err(why));
                }
            }
            let length = |i: usize| {
                DVec2::from(centre(line.points[i])).distance(centre(line.points[i + 1]).into())
            };
            let mut at = 0;
            for part in state.chunk_by(|a, b| a.is_ok() == b.is_ok()) {
                let (from, to) = (at, at + part.len());
                at = to;
                if let Err(why) = part[0]
                    && from > 0
                    && to < state.len()
                    && (from..to).map(length).sum::<f64>() < SHORT_BREAK_M
                {
                    *breaks.entry(why).or_default() += 1;
                }
            }
            for (w, state) in line.points.windows(2).zip(state) {
                let (a, b) = (DVec2::from(centre(w[0])), DVec2::from(centre(w[1])));
                out.push((
                    PlainRun {
                        way: self.way(w),
                        why: state.err().unwrap_or(Plain::Short),
                        length_m: a.distance(b),
                        at: a.midpoint(b).into(),
                    },
                    state.is_ok(),
                ));
            }
        }
        (out, breaks)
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
        // The plain ribbon itself hangs over the slope here.
        if s.level - h > MAX_RAISED_M {
            return Err(Skip::Raised);
        }
        // Taper into the original ground. A full-height bank here
        // would stick up through the adjacent draped span.
        // Two centimetres of clearance also allow for the change
        // in dry triangle diagonals across a rolling hillside.
        s.bed = h - 0.02;
    }
    // The ribbon climbs a rock wall here: no place to run out.
    if (samples[1].level - samples[3].level).abs() > MAX_CROSSFALL * edge.length() {
        return Err(Skip::Transition);
    }
    samples[2].bed = samples[2].level - 0.35;
    for (bank, edge) in [(0, 1), (4, 3)] {
        let p = samples[bank].p;
        samples[bank].level = samples[edge].level;
        samples[bank].bed = g.pkg.surface_height(p.x, p.y).ok_or(Skip::Border)? - 0.02;
    }
    Ok(samples)
}

/// How much of the bed shows `at` metres into a run of `length` metres.
fn taper(at: f64, length: f64) -> f64 {
    let t = (at.min(length - at) / f64::from(TAPER_M)).min(1.);
    t * t * (3. - 2. * t)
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
    let ground = |[x, z]: [f64; 2]| g.pkg.surface_height(x, z).ok_or(Skip::Border);
    let mut raw = vec![start[2].level];
    let mut distance = vec![0.];
    // On a cross slope the lower bank must not become a wall.
    let mut cap = vec![f64::INFINITY];
    for s in middle {
        let h = ground(s.centre)? - INSET_M;
        raw.push(s.level.clamp(h - 0.1, h + 0.1));
        distance.push(s.distance_m - from);
        // The ground beside it, also half way to the next section.
        let along = -DVec2::from(s.right).perp() * 1.5;
        let mut side = f64::INFINITY;
        for offset in [-s.half_width, s.half_width] {
            for step in [-1., 0., 1.] {
                let p = DVec2::from(s.at(offset)) + along * step;
                side = side.min(ground(p.into())?);
            }
        }
        // Off the last row the shore still lies on the ground.
        let share = taper(s.distance_m - from, to - from);
        cap.push(side + MAX_RAISED_M / share.max(0.01));
    }
    raw.push(end[2].level);
    distance.push(to - from);
    let fit = |cap: &dyn Fn(usize) -> f64| downhill(&raw, &distance, [None, None], false, cap);
    let levels = fit(&|i| cap[i]).map_err(|_| {
        if fit(&|_| f64::INFINITY).is_ok() {
            Skip::Raised
        } else {
            Skip::Transition
        }
    })?;
    // A ground triangle can dip below both survey sections. Look at
    // the actual clipped shore. If necessary, lower the adjacent rows
    // together and solve the same downhill constraints once more.
    let tile = bed_tile(g, [start, end], middle, &distance, &levels)?;
    if !lower_shores(g, &tile, from, &distance, &levels, &mut cap)? {
        return Ok(tile);
    }
    let lowered = fit(&|i| cap[i]).map_err(|_| Skip::Raised)?;
    let tile = bed_tile(g, [start, end], middle, &distance, &lowered)?;
    if lower_shores(g, &tile, from, &distance, &lowered, &mut cap)? {
        return Err(Skip::Raised);
    }
    Ok(tile)
}

/// Tighten the limits on both sides of any dip in the triangulated shore.
/// The two end rows stay on the original ribbon. The first and last ten
/// metres can follow its crossfall while the bed fades out.
fn lower_shores(
    g: &Grid,
    tile: &WaterTile,
    from: f64,
    distance: &[f64],
    levels: &[f64],
    cap: &mut [f64],
) -> Result<bool, Skip> {
    let length = distance[distance.len() - 1];
    let mut raised = false;
    for face in tile.cells.values().flat_map(|c| &c.faces) {
        if face.surface != Surface::Stream {
            continue;
        }
        for v in face.indices.map(|i| &tile.vertices[i as usize]) {
            if v.shore_m.abs() >= 0.02 {
                continue;
            }
            let [x, _, z] = v.bed.map(f64::from);
            let ground = g
                .pkg
                .surface_height(x + g.origin.x, z + g.origin.y)
                .ok_or(Skip::Border)?;
            let rise = f64::from(v.level) - ground;
            let at = (f64::from(v.station_m) - from).clamp(0., length);
            let limit = if at.min(length - at) < f64::from(TAPER_M) {
                MAX_RAISED_M + 0.2
            } else {
                MAX_RAISED_M
            };
            if rise <= limit {
                continue;
            }
            // Only the tapered share of a level change reaches the
            // water's edge. Allow 1 mm for rounding to stored f32 heights.
            let i = distance.partition_point(|&d| d < at);
            for j in i.saturating_sub(1).max(1)..=i.min(distance.len() - 2) {
                let drop = (rise - limit + 0.001) / taper(distance[j], length);
                cap[j] = cap[j].min(levels[j] - drop);
            }
            raised = true;
        }
    }
    Ok(raised)
}

fn bed_tile(
    g: &Grid,
    [start, end]: [Row; 2],
    middle: &[Section],
    distance: &[f64],
    levels: &[f64],
) -> Result<WaterTile, Skip> {
    let (from, to) = (start[2].station_m, end[2].station_m);
    let mut rows = vec![start];
    for (i, &section) in middle.iter().enumerate() {
        // Off the last row the bed deepens and the banks rise gradually.
        let share = taper(distance[i + 1], to - from);
        let mut s = section;
        s.level = levels[i + 1];
        let slope = (levels[i] - levels[i + 2]) / (distance[i + 2] - distance[i]);
        let speed = (0.12 + slope.sqrt() * 3.5 * s.half_width.sqrt()).min(1.8);
        let mut samples = row(s, speed * share.max(0.05));
        for (j, v) in samples.iter_mut().enumerate() {
            let ground = g.pkg.surface_height(v.p.x, v.p.y).ok_or(Skip::Border)?;
            let mix = |plain: f64, own: f64| plain + (own - plain) * share;
            match j {
                0 | 4 => v.bed = mix(ground - 0.02, v.bed),
                2 => v.bed = mix(v.level - 0.35, v.bed),
                _ => {
                    v.bed = mix(ground - 0.02, v.bed);
                    v.level = mix(ground + 0.08, v.level);
                }
            }
        }
        rows.push(samples);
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
