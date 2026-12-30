//! Fit narrow streams on whole, directed reaches before cutting tiles.
//! Keep the mapped junctions and structures and one level at each shared
//! node. Return exceptions explicitly so a pilot can retain its original
//! surface there. The fit never edits the road graph or the source DEM.

use glam::DVec2;

use super::network::{Channel, Control, Network};
use crate::landuse::SURFACE_MIN_WIDTH_M;
use crate::shore::RIBBON_MIN_WIDTH_M;

mod bends;

/// A fit may fill a local dip of the DEM by this much, and cut a notch of
/// up to [`MAX_CUT_M`] through a bump, but not through a ridge.
pub const MAX_ADJUSTMENT_M: f64 = 0.75;
pub const MAX_CUT_M: f64 = 1.25;
/// Maximum drop per horizontal metre away from a mapped fall.
const MAX_GRADE: f64 = 0.30;
/// The water surface sits just below the surrounding ground.
pub(super) const INSET_M: f64 = 0.10;
/// Distance between the wet edge and the top of the bank.
pub const MARGIN_M: f64 = 0.55;

pub type Point = [f64; 2];

/// A sample across a channel. Positive offsets point to the right when
/// looking downstream in package coordinates (+z south).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Section {
    pub centre: Point,
    pub right: Point,
    pub level: f64,
    pub half_width: f64,
    pub depth: f64,
    pub distance_m: f64,
}

impl Section {
    pub fn at(&self, offset: f64) -> Point {
        (DVec2::from(self.centre) + DVec2::from(self.right) * offset).into()
    }

    /// Outer bank, shore, bed, shore and outer bank, in (x,y,z) metres.
    /// The two shore vertices also belong to the water surface.
    pub fn bed(&self) -> [[f64; 3]; 5] {
        let w = self.half_width;
        let outer = w + MARGIN_M;
        [
            (-outer, INSET_M),
            (-w, 0.),
            (0., -self.depth),
            (w, 0.),
            (outer, INSET_M),
        ]
        .map(|(offset, y)| {
            let [x, z] = self.at(offset);
            [x, self.level + y, z]
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reach {
    pub way: i64,
    pub ends: [i64; 2],
    /// Whether the water itself begins or ends there: a source, a pond's
    /// shore or a stream that runs out.
    pub open: [bool; 2],
    pub sections: Vec<Section>,
    /// Spans touching a protected footprint stay on the original mesh.
    pub protected: Vec<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Exception {
    Ambiguous,
    Seasonal,
    Engineered,
    MissingHeight,
    Uphill,
    TooSteep,
    TooDeep,
    FoldedBank,
}

#[derive(Debug, Default, PartialEq)]
pub struct Profiles {
    pub reaches: Vec<Reach>,
    /// Way ID, start and end nodes, and why the original surface stays.
    pub skipped: Vec<(i64, [i64; 2], Exception)>,
    /// The parts of a reach left out between its fitted parts: way, course
    /// and reason.
    pub gaps: Vec<(i64, Vec<Point>, Exception)>,
}

/// A part of a reach shorter than this is not worth a bed (m).
const MIN_PART_M: f64 = 25.;

type Fit = (
    Vec<DVec2>,
    Vec<Part>,
    Vec<(std::ops::Range<usize>, Exception)>,
);
type Part = (std::ops::Range<usize>, Vec<Section>, Vec<bool>);

/// Terrain height at a point, explicit water level at a control node
/// (for example a pond inlet), and protected space around a segment.
/// The last callback receives the full radius including the bank. Include
/// the 40 cm allowance on the road side of that test.
pub struct Survey<'a> {
    pub ground: &'a dyn Fn(Point) -> Option<f64>,
    pub level: &'a dyn Fn(i64) -> Option<f64>,
    pub blocked: &'a dyn Fn(Point, Point, f64) -> bool,
}

impl Network {
    /// Work in way ID order. Endpoints of each reach are fixed, including
    /// a tributary meeting another way at an interior node.
    pub fn profiles(&self, survey: &Survey<'_>) -> Profiles {
        let mut out = Profiles::default();
        let nearby = bends::Obstacles::new(self);
        for line in self.channels.values() {
            if line.covered || !(RIBBON_MIN_WIDTH_M..SURFACE_MIN_WIDTH_M).contains(&line.width_m) {
                continue;
            }
            let mut start = 0;
            for i in 1..line.nodes.len() {
                if i + 1 < line.nodes.len() && !self.nodes[&line.nodes[i]].anchored() {
                    continue;
                }
                let ids = &line.nodes[start..=i];
                let ends = [line.nodes[start], line.nodes[i]];
                match self.fit(line, ids, &nearby, survey) {
                    Ok((path, parts, gaps)) => {
                        let open = [
                            self.nodes[&ends[0]].incoming.is_empty(),
                            self.nodes[&ends[1]].outgoing.is_empty(),
                        ];
                        let shore = ends.map(|n| self.nodes[&n].control == Some(Control::Shore));
                        for (at, sections, protected) in parts {
                            out.reaches.push(Reach {
                                way: line.way,
                                ends,
                                open: [
                                    at.start == 0 && (open[0] || shore[0]),
                                    at.end == path.len() && (open[1] || shore[1]),
                                ],
                                sections,
                                protected,
                            });
                        }
                        for (at, why) in gaps {
                            let course = path[at].iter().map(DVec2::to_array).collect();
                            out.gaps.push((line.way, course, why));
                        }
                    }
                    Err(reason) => out.skipped.push((line.way, ends, reason)),
                }
                start = i;
            }
        }
        out
    }

    fn fit(
        &self,
        line: &Channel,
        ids: &[i64],
        nearby: &bends::Obstacles,
        survey: &Survey<'_>,
    ) -> Result<Fit, Exception> {
        let ends = [ids[0], ids[ids.len() - 1]];
        if line.tidal || ends.iter().any(|id| self.nodes[id].ambiguous()) {
            return Err(Exception::Ambiguous);
        }
        if line.intermittent || line.seasonal.is_some() {
            return Err(Exception::Seasonal);
        }
        if line.engineered {
            return Err(Exception::Engineered);
        }
        let half = line.width_m * 0.5;
        let radius = half + MARGIN_M;
        let points: Vec<_> = ids
            .iter()
            .map(|id| DVec2::from(self.nodes[id].point))
            .collect();
        let path = bends::path(&points, half, |a, b| {
            (survey.blocked)(a, b, radius) || nearby.intersects(line.way, a, b, radius)
        })?;
        let raw: Vec<f64> = path
            .iter()
            .map(|&p| {
                (survey.ground)(p.to_array())
                    .filter(|h| h.is_finite())
                    .map(|h| h - INSET_M)
                    .ok_or(Exception::MissingHeight)
            })
            .collect::<Result<_, _>>()?;
        let mut station = vec![0.];
        for pair in path.windows(2) {
            station.push(station.last().unwrap() + pair[0].distance(pair[1]));
        }
        let fall = matches!(
            self.nodes[&ends[0]].control,
            Some(Control::Waterfall | Control::Weir)
        );
        let levels = ends.map(survey.level);
        let n = path.len();
        let part = |at: std::ops::Range<usize>| -> Result<Part, Exception> {
            let levels = [
                levels[0].filter(|_| at.start == 0),
                levels[1].filter(|_| at.end == n),
            ];
            let fall = fall && at.start == 0;
            let (sections, protected) = self.sections(
                half,
                &path[at.clone()],
                &raw[at.clone()],
                &station[at.clone()],
                levels,
                fall,
                survey,
            )?;
            Ok((at, sections, protected))
        };
        let why = match part(0..n) {
            Ok(whole) => return Ok((path, vec![whole], vec![])),
            Err(why) => why,
        };
        // One ridge, step or tight bend does not cost the whole reach its
        // bed: each part is fitted under the same limits, the rest stays
        // plain.
        let (mut parts, mut gaps) = (Vec::new(), Vec::new());
        let (mut lo, mut from) = (0, 0);
        while let Some(least) = (lo + 1..n).find(|&i| station[i] - station[lo] >= MIN_PART_M) {
            let mut best = None;
            let (mut short, mut far) = (least + 1, n + 1);
            while short < far {
                let hi = (short + far) / 2;
                if let Ok(p) = part(lo..hi) {
                    best = Some(p);
                    short = hi + 1;
                } else {
                    far = hi;
                }
            }
            let Some(p) = best else {
                lo += 1;
                continue;
            };
            let end = p.0.end;
            if lo > from {
                gaps.push((from..lo + 1, part(from..end).err().unwrap_or(why)));
            }
            parts.push(p);
            // The parts share no span: the step between them stays plain.
            from = end - 1;
            lo = end;
        }
        if parts.is_empty() {
            return Err(why);
        }
        if from + 1 < n {
            gaps.push((from..n, part(from..n).err().unwrap_or(why)));
        }
        Ok((path, parts, gaps))
    }

    /// The sections along `path`, or why no bed fits there.
    #[allow(clippy::too_many_arguments)]
    fn sections(
        &self,
        half: f64,
        path: &[DVec2],
        raw: &[f64],
        station: &[f64],
        ends: [Option<f64>; 2],
        fall: bool,
        survey: &Survey<'_>,
    ) -> Result<(Vec<Section>, Vec<bool>), Exception> {
        let radius = half + MARGIN_M;
        let levels = downhill(raw, station, ends, fall, &|_| f64::INFINITY)?;
        let mut sections = Vec::with_capacity(path.len());
        for (i, &centre) in path.iter().enumerate() {
            let incoming = centre - path[i.saturating_sub(1)];
            let outgoing = path[(i + 1).min(path.len() - 1)] - centre;
            let tangent = (incoming.normalize_or_zero() + outgoing.normalize_or_zero())
                .try_normalize()
                .ok_or(Exception::FoldedBank)?;
            sections.push(Section {
                centre: centre.into(),
                right: tangent.perp().into(),
                level: levels[i],
                half_width: half,
                depth: (half * 0.22).clamp(0.18, 0.45),
                distance_m: station[i] - station[0],
            });
        }
        let mut protected = Vec::new();
        for w in sections.windows(2) {
            let (a, b) = (w[0], w[1]);
            // Both offset banks must advance along both tangents. A fold
            // at a very tight turn cannot be fixed by swapping two indices.
            for side in [-radius, radius] {
                let delta = DVec2::from(b.at(side)) - DVec2::from(a.at(side));
                if [a, b]
                    .iter()
                    .any(|s| delta.perp_dot(DVec2::from(s.right)) <= 1e-6)
                {
                    return Err(Exception::FoldedBank);
                }
            }
            protected.push((survey.blocked)(a.centre, b.centre, radius));
        }
        if bends::overlaps(&sections, radius) {
            return Err(Exception::FoldedBank);
        }
        Ok((sections, protected))
    }
}

/// The levels of a stream over its stations: never uphill, no steeper than
/// [`MAX_GRADE`], within the adjustment and the cut of the ground and
/// nowhere above `cap`. Finds a profile whenever there is one: what the rest of the
/// stream still needs bounds each level, so one bump never breaks a run
/// that could go on through it.
pub(super) fn downhill(
    raw: &[f64],
    distance: &[f64],
    ends: [Option<f64>; 2],
    fall: bool,
    cap: &dyn Fn(usize) -> f64,
) -> Result<Vec<f64>, Exception> {
    let last = raw.len() - 1;
    let top = ends[0].unwrap_or(raw[0]);
    let bottom = ends[1].unwrap_or(raw[last]);
    if !top.is_finite() || !bottom.is_finite() {
        return Err(Exception::MissingHeight);
    }
    if top < bottom {
        return Err(Exception::Uphill);
    }
    if !fall && top - bottom > MAX_GRADE * (distance[last] - distance[0]) {
        return Err(Exception::TooSteep);
    }
    if (top - raw[0]).abs().max((bottom - raw[last]).abs()) > MAX_ADJUSTMENT_M {
        return Err(Exception::TooDeep);
    }
    // Only a drop just downstream of a mapped fall can exceed the grade.
    let drop = |i: usize| {
        if i == 0 && fall {
            f64::INFINITY
        } else {
            MAX_GRADE * (distance[i + 1] - distance[i])
        }
    };
    let mut wanted = vec![top];
    let mut range = vec![[top; 2]];
    for (i, &h) in raw.iter().enumerate().take(last).skip(1) {
        wanted.push(h.min(cap(i)));
        range.push([h - MAX_CUT_M, (h + MAX_ADJUSTMENT_M).min(cap(i))]);
    }
    range.push([bottom; 2]);
    for i in (0..last).rev() {
        let [low, high] = range[i + 1];
        range[i][0] = range[i][0].max(low);
        range[i][1] = range[i][1].min(high + drop(i));
        if range[i][0] > range[i][1] + 1e-9 {
            return Err(Exception::TooDeep);
        }
    }
    let mut fitted = vec![top];
    for (i, h) in super::non_increasing(&wanted[1..]).into_iter().enumerate() {
        let (prev, [low, high]) = (fitted[i], range[i + 1]);
        fitted.push(h.max(low).max(prev - drop(i)).min(high).min(prev));
    }
    fitted.push(bottom);
    Ok(fitted)
}

#[cfg(test)]
mod tests;
